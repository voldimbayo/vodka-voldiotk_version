//! The auto frame-rate cap (`frame_rate_auto`, `LARP_FRAME_RATE_AUTO`).
//!
//! The title's `frame_rate` is both the interval it paces its frames by and
//! the least step of its game clock: at a cap of 30 each frame moves the
//! world by a thirtieth of a second, however long the frame took. A card
//! that only holds 25 frames a second then plays the game at 25/30 of its
//! speed: the player's character walks in slow motion and the controls
//! feel late. Frame generation does not help, as it adds pictures, not
//! game ticks.
//!
//! This governor measures every frame once (at the settings manager's
//! condition, `settings::asking`, which the title asks every frame):
//!
//! * the frame's length, from one call to the next;
//! * the work in it: the length less the time the frame waits slept
//!   waiting for the cap's next tick (`larp_gpu::frame::waited_us`), which
//!   is what the card and the title really needed.
//!
//! When the frames stay longer than the cap's interval for
//! [`LOWER_AFTER_MS`], the cap goes down to the highest one the measured
//! work fits in (60, 40, 30, 20). When the work stays well inside the next
//! higher cap's interval for [`RAISE_AFTER_MS`], it goes back up, one step
//! at a time, never above the cap the player chose (the ceiling). Hitches
//! and loading screens (a frame over [`HITCH_MS`]) are not counted.
//!
//! The cap it picks is given to the title like a change from the menu
//! (F10), without saving it: the settings file keeps the player's cap.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// The caps the title takes (`frame_rate`'s choices), lowest first.
pub const CAPS: [u32; 4] = [20, 30, 40, 60];
/// How long frames must miss the cap before it goes down.
pub const LOWER_AFTER_MS: f64 = 1500.0;
/// How long the work must fit the next cap with room before it goes up.
pub const RAISE_AFTER_MS: f64 = 5000.0;
/// No raise for this long after a lowering (no back and forth in a scene
/// that sits on the edge).
pub const COOLDOWN_AFTER_LOWER_MS: f64 = 12_000.0;
/// No second raise for this long after one (each step is looked at first).
pub const COOLDOWN_AFTER_RAISE_MS: f64 = 3000.0;
/// A cap the frames missed is not tried again for this long, doubled at every
/// new miss of it up to [`MOST_BLOCK_MS`]: in a world, the work measured at a
/// lower cap understates what a higher one needs (the title's other threads
/// and the card run alongside the waits), so without it the cap went 20, 30,
/// 20, 30 every half minute on a card that held 20 to 25 (run of 2026-12-12).
pub const FIRST_BLOCK_MS: f64 = 30_000.0;
pub const MOST_BLOCK_MS: f64 = 600_000.0;
/// A cap held this long without a miss gets its first block back.
pub const FORGIVE_AFTER_MS: f64 = 120_000.0;
/// A frame longer than this is a hitch or a load, not the card's pace.
pub const HITCH_MS: f64 = 250.0;
/// Frames this much longer than the cap's interval miss it (5 %: a game a twentieth slower is the most left).
const MISS_MARGIN: f64 = 1.05;
/// The work must fit in this part of the next cap's interval to raise.
const RAISE_ROOM: f64 = 0.80;
/// The cap picked on a lowering leaves this much room over the work.
const LOWER_ROOM: f64 = 1.05;
/// Weight of a new frame in the running averages.
const SMOOTHING: f64 = 0.08;

/// The governor's arithmetic, without clocks (unit-tested below).
#[derive(Debug, Clone)]
pub struct Governor {
    ceiling: u32,
    cap: u32,
    frame_ms: f64,
    work_ms: f64,
    primed: bool,
    slow_ms: f64,
    fast_ms: f64,
    cooldown_ms: f64,
    /// Per cap of [`CAPS`]: how long it stays blocked, and the block its
    /// next miss gets.
    blocked_ms: [f64; CAPS.len()],
    next_block_ms: [f64; CAPS.len()],
    /// How long the cap has been held without a miss.
    held_ms: f64,
}

/// The index of `cap` in [`CAPS`].
fn index(cap: u32) -> usize {
    CAPS.iter().position(|&c| c == cap).unwrap_or(0)
}

impl Governor {
    pub fn new(ceiling: u32) -> Self {
        let ceiling = ceiling.max(CAPS[0]);
        Self {
            ceiling,
            cap: ceiling,
            frame_ms: 0.0,
            work_ms: 0.0,
            primed: false,
            slow_ms: 0.0,
            fast_ms: 0.0,
            cooldown_ms: 0.0,
            blocked_ms: [0.0; CAPS.len()],
            next_block_ms: [FIRST_BLOCK_MS; CAPS.len()],
            held_ms: 0.0,
        }
    }

    /// The cap the governor holds now.
    pub fn cap(&self) -> u32 {
        self.cap
    }

    /// The running average of the work in a frame, in frames a second
    /// (what the card would hold uncapped); 0 before any frame.
    pub fn card_fps(&self) -> f64 {
        if self.work_ms > 0.0 { 1000.0 / self.work_ms } else { 0.0 }
    }

    fn forget(&mut self) {
        self.slow_ms = 0.0;
        self.fast_ms = 0.0;
    }

    /// One frame of `frame_ms`, of which `waited_ms` slept for the cap,
    /// under the player's `ceiling`. A new cap to give the title, if any.
    pub fn frame(&mut self, frame_ms: f64, waited_ms: f64, ceiling: u32) -> Option<u32> {
        let ceiling = ceiling.max(CAPS[0]);
        if ceiling != self.ceiling {
            // The player chose another cap: it is the title's now, and the
            // new ceiling.
            *self = Self::new(ceiling);
            return None;
        }
        if !frame_ms.is_finite() || frame_ms <= 0.0 || frame_ms > HITCH_MS {
            self.forget();
            return None;
        }
        let work = (frame_ms - waited_ms.clamp(0.0, frame_ms)).max(0.1);
        if self.primed {
            self.frame_ms += (frame_ms - self.frame_ms) * SMOOTHING;
            self.work_ms += (work - self.work_ms) * SMOOTHING;
        } else {
            self.frame_ms = frame_ms;
            self.work_ms = work;
            self.primed = true;
        }
        self.cooldown_ms = (self.cooldown_ms - frame_ms).max(0.0);
        for b in &mut self.blocked_ms {
            *b = (*b - frame_ms).max(0.0);
        }
        self.held_ms += frame_ms;
        if self.held_ms >= FORGIVE_AFTER_MS {
            self.next_block_ms[index(self.cap)] = FIRST_BLOCK_MS;
        }

        let interval = 1000.0 / f64::from(self.cap);
        if self.frame_ms > interval * MISS_MARGIN && self.cap > CAPS[0] {
            self.slow_ms += frame_ms;
            self.fast_ms = 0.0;
            if self.slow_ms >= LOWER_AFTER_MS {
                let wanted = self.work_ms * LOWER_ROOM;
                let next = CAPS
                    .iter()
                    .copied()
                    .filter(|&c| c < self.cap && 1000.0 / f64::from(c) >= wanted)
                    .max()
                    .unwrap_or(CAPS[0]);
                self.forget();
                self.cooldown_ms = COOLDOWN_AFTER_LOWER_MS;
                // The cap missed is blocked, longer at each miss.
                let missed = index(self.cap);
                self.blocked_ms[missed] = self.next_block_ms[missed];
                self.next_block_ms[missed] = (self.next_block_ms[missed] * 2.0).min(MOST_BLOCK_MS);
                if next != self.cap {
                    self.cap = next;
                    self.held_ms = 0.0;
                    return Some(next);
                }
            }
            return None;
        }
        self.slow_ms = (self.slow_ms - frame_ms * 0.5).max(0.0);

        let higher = CAPS.iter().copied().find(|&c| c > self.cap && c <= self.ceiling);
        match higher {
            Some(up)
                if self.cooldown_ms <= 0.0
                    && self.blocked_ms[index(up)] <= 0.0
                    && self.work_ms < 1000.0 / f64::from(up) * RAISE_ROOM =>
            {
                self.fast_ms += frame_ms;
                if self.fast_ms >= RAISE_AFTER_MS {
                    self.forget();
                    self.cooldown_ms = COOLDOWN_AFTER_RAISE_MS;
                    self.cap = up;
                    self.held_ms = 0.0;
                    return Some(up);
                }
            }
            _ => self.fast_ms = 0.0,
        }
        None
    }
}

struct Live {
    governor: Governor,
    last: Option<(Instant, u64)>,
}

static ENABLED: AtomicBool = AtomicBool::new(true);
/// Set when the option is turned off with a lowered cap: the next frame
/// gives the ceiling back.
static RESTORE: AtomicBool = AtomicBool::new(false);
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

fn live() -> std::sync::MutexGuard<'static, Option<Live>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The option's value (`settings::ours`).
pub fn set_enabled(on: bool) {
    let was = ENABLED.swap(on, Ordering::AcqRel);
    if was && !on {
        let lowered = live().as_ref().is_some_and(|l| l.governor.cap() < l.governor.ceiling);
        RESTORE.store(lowered, Ordering::Release);
        *live() = None;
    }
    if on && !was {
        *live() = None;
    }
    tracing::info!(on, "auto frame-rate cap");
}

/// Whether [`frame`] has anything to do this frame.
pub fn active() -> bool {
    ENABLED.load(Ordering::Acquire) || RESTORE.load(Ordering::Acquire)
}

/// Once a frame, from the settings manager's condition: the cap to give the
/// title now, if it changes. `ceiling` is the player's cap.
pub fn frame(ceiling: u32) -> Option<u32> {
    if RESTORE.swap(false, Ordering::AcqRel) {
        println!("frame rate     auto cap off: back to {ceiling} frames a second");
        return Some(ceiling);
    }
    if !ENABLED.load(Ordering::Acquire) {
        return None;
    }
    let now = Instant::now();
    let waited = larp_gpu::frame::waited_us();
    let mut guard = live();
    let l = guard.get_or_insert_with(|| Live { governor: Governor::new(ceiling), last: None });
    let (then, waited_then) = l.last.replace((now, waited))?;
    let frame_ms = now.duration_since(then).as_secs_f64() * 1000.0;
    let waited_ms = waited.saturating_sub(waited_then) as f64 / 1000.0;
    let new = l.governor.frame(frame_ms, waited_ms, ceiling)?;
    println!(
        "frame rate     auto cap: {new} frames a second (the card holds about {:.0}; ceiling {ceiling})",
        l.governor.card_fps()
    );
    Some(new)
}

/// A line for the menu (F10).
pub fn status() -> String {
    if !ENABLED.load(Ordering::Acquire) {
        return String::new();
    }
    match live().as_ref() {
        Some(l) if l.governor.card_fps() > 0.0 => format!(
            "cap {} now · card about {:.0} fps",
            l.governor.cap(),
            l.governor.card_fps()
        ),
        _ => "measuring".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `seconds` of frames whose work is `work_ms`, paced by the
    /// governor's cap as the title is (a frame lasts the longer of the
    /// work and the cap's interval). The caps it gave, in order.
    fn run(g: &mut Governor, work_ms: f64, seconds: f64, ceiling: u32) -> Vec<u32> {
        let mut given = Vec::new();
        let mut t = 0.0;
        while t < seconds * 1000.0 {
            let interval = 1000.0 / f64::from(g.cap());
            let frame = work_ms.max(interval);
            if let Some(c) = g.frame(frame, frame - work_ms, ceiling) {
                given.push(c);
            }
            t += frame;
        }
        given
    }

    #[test]
    fn a_card_that_misses_30_goes_to_20_and_stays() {
        let mut g = Governor::new(30);
        // 25 fps of work: slow motion at a cap of 30.
        assert_eq!(run(&mut g, 40.0, 10.0, 30), vec![20]);
        assert_eq!(run(&mut g, 40.0, 60.0, 30), Vec::<u32>::new());
        assert_eq!(g.cap(), 20);
    }

    #[test]
    fn room_raises_one_step_at_a_time_up_to_the_ceiling_only() {
        let mut g = Governor::new(60);
        assert_eq!(run(&mut g, 45.0, 5.0, 60), vec![20]);
        // The card gets faster (a lighter scene): 100 fps of work.
        let given = run(&mut g, 10.0, 60.0, 60);
        assert_eq!(given, vec![30, 40, 60]);
        // Never above the ceiling.
        let mut g = Governor::new(30);
        assert_eq!(run(&mut g, 10.0, 60.0, 30), Vec::<u32>::new());
        assert_eq!(g.cap(), 30);
    }

    #[test]
    fn a_lowering_jumps_straight_to_the_cap_the_work_fits() {
        let mut g = Governor::new(60);
        // 28 ms of work: misses 60 and 40, fits 30.
        assert_eq!(run(&mut g, 28.0, 5.0, 60), vec![30]);
    }

    #[test]
    fn hitches_and_loads_are_not_counted() {
        let mut g = Governor::new(30);
        for _ in 0..50 {
            assert_eq!(g.frame(900.0, 0.0, 30), None);
        }
        assert_eq!(g.cap(), 30);
    }

    #[test]
    fn no_back_and_forth_on_the_edge() {
        let mut g = Governor::new(30);
        // Work right on the line of 30: lowered once, then the 80 % room
        // rule keeps it from climbing back.
        let given = run(&mut g, 36.0, 120.0, 30);
        assert_eq!(given, vec![20]);
    }

    /// The run of 2026-12-12: at a cap of 20 the measured work looked like
    /// 70 fps of room, at 30 the frames took 45 ms. Without blocks the cap
    /// went 20, 30, 20, 30 every half minute.
    #[test]
    fn a_cap_missed_is_not_tried_again_soon() {
        let mut g = Governor::new(30);
        let mut given = Vec::new();
        let mut t = 0.0;
        while t < 600_000.0 {
            let (frame, waited) = if g.cap() == 30 { (45.0, 0.0) } else { (50.0, 36.0) };
            if let Some(c) = g.frame(frame, waited, 30) {
                given.push((t, c));
            }
            t += frame;
        }
        // Tries at 30 back off: 30 s, 60 s, 120 s, 240 s apart at least.
        let raises: Vec<f64> = given.iter().filter(|(_, c)| *c == 30).map(|(t, _)| *t).collect();
        assert!(raises.len() <= 4, "{given:?}");
        for w in raises.windows(2) {
            assert!(w[1] - w[0] >= 30_000.0, "{given:?}");
        }
        // Most of the time at 20, the cap the card holds.
        assert!(given.len() <= 9, "{given:?}");
    }

    #[test]
    fn a_held_cap_is_forgiven() {
        let mut g = Governor::new(30);
        run(&mut g, 40.0, 5.0, 30);
        assert_eq!(g.cap(), 20);
        // The card gets faster for good: back to 30 once the block is over.
        let given = run(&mut g, 15.0, 120.0, 30);
        assert_eq!(given, vec![30]);
    }

    #[test]
    fn a_new_ceiling_from_the_player_resets() {
        let mut g = Governor::new(30);
        run(&mut g, 40.0, 5.0, 30);
        assert_eq!(g.cap(), 20);
        assert_eq!(g.frame(25.0, 0.0, 60), None);
        assert_eq!(g.cap(), 60);
    }
}
