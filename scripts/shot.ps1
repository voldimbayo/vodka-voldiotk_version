# Capture la fenetre du jeu (ou l'ecran entier) dans un PNG ; optionnellement
# l'amene au premier plan et envoie une touche (SendInput, vue par le jeu).
param([string]$Out = "D:\vodka\shot.png", [string]$Key = "", [int]$Times = 1)
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
"@
$p = Get-Process vodka -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if ($p) {
  [W]::ShowWindow($p.MainWindowHandle, 9) | Out-Null
  [W]::SetForegroundWindow($p.MainWindowHandle) | Out-Null
  Start-Sleep -Milliseconds 700
  if ($Key) {
    $vk = @{ enter = 0x0D; space = 0x20; esc = 0x1B; f9 = 0x78; f10 = 0x79; w = 0x57 }[$Key.ToLower()]
    for ($i = 0; $i -lt $Times; $i++) {
      $sc = [byte][W]::MapVirtualKey($vk, 0)
      [W]::keybd_event([byte]$vk, $sc, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 120
      [W]::keybd_event([byte]$vk, $sc, 2, [UIntPtr]::Zero); Start-Sleep -Milliseconds 900
    }
  }
}
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
$small = New-Object System.Drawing.Bitmap $bmp, ([int]($b.Width / 2)), ([int]($b.Height / 2))
$small.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"saved $Out  window: $(if ($p) { $p.MainWindowTitle } else { 'none' })"
