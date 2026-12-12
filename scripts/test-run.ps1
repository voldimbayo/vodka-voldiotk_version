# Lance vodka.exe exactement comme vodka-launcher (process.rs prepare_command),
# enregistre sa sortie, puis l'arrête après $Seconds secondes.
param([int]$Seconds = 240, [string]$Log = "D:\vodka\test-run.log", [switch]$Prepare)

$cfg = Get-Content "$env:APPDATA\app.skuza.vodka\launcher-config.json" -Raw | ConvertFrom-Json
$p = $cfg.paths; $l = $cfg.launch
$root = Split-Path $p.larpExe

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $p.larpExe
$psi.WorkingDirectory = $root
$psi.UseShellExecute = $false
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
foreach ($k in @($psi.EnvironmentVariables.Keys)) { if ($k -like 'LARP_*') { $psi.EnvironmentVariables.Remove($k) } }
$e = $psi.EnvironmentVariables
$e['LARP_LOG'] = 'info'; $e['NO_COLOR'] = '1'
$e['LARP_GAME_DIR'] = $p.gameDir
$e['LARP_CACHE_DIR'] = $p.cacheDir
$e['LARP_SHADER_REPLACE'] = Join-Path $root 'shader-replace'
$e['LARP_DATA_DIR'] = $p.dataDir
$e['LARP_DLSS_PATH'] = Join-Path $root 'dlss'
$e['LARP_FSR_PATH'] = Join-Path $root 'fsr'
$e['LARP_XESS_PATH'] = Join-Path $root 'xess'
$e['LARP_STREAMLINE_DIR'] = Join-Path $root 'streamline'
$bind = Join-Path $p.gameDir 'bindings.ini'; if (Test-Path $bind) { $e['LARP_MNK_BINDINGS'] = $bind }
if ($l.useMfgUnlocker) { $e['LARP_MFG_UNLOCKER'] = Join-Path $root 'mfg\MFGUnlocker.dll' }
$e['LARP_RT'] = 'hardware'
$e['LARP_SUBRENDER_WORKERS'] = "$($l.subrenderWorkers)"
$e['LARP_LAZY_PIPELINES'] = $(if ($l.lazyPipelines) { '1' } else { '0' })
$e['LARP_PERF_OVERLAY'] = '1'
$e['LARP_ULTRAWIDE'] = '0'
if (-not $l.allowTearing) { $e['LARP_NO_TEARING'] = '1' }
if ($l.vsync) { $e['LARP_VSYNC'] = '1' }
if (-not $l.asyncCompute) { $e['LARP_ASYNC_COMPUTE'] = '0' }

if ($Prepare) {
    $args = @('prepare-shaders', "`"$($p.gameDir)`"", '--pipelines')
} else {
    $args = @('run', "`"$(Join-Path $p.gameDir 'game_scarlett_master.exe')`"", '--execute', '--console', $l.console, '--')
    if ($l.skipIntro) { $args += '-skipToIIS' }
}
$psi.Arguments = $args -join ' '

$proc = New-Object System.Diagnostics.Process
$proc.StartInfo = $psi
$out = [System.Collections.Concurrent.ConcurrentQueue[string]]::new()
$h = { if ($EventArgs.Data) { $Event.MessageData.Enqueue($EventArgs.Data) } }
Register-ObjectEvent $proc OutputDataReceived -Action $h -MessageData $out | Out-Null
Register-ObjectEvent $proc ErrorDataReceived -Action $h -MessageData $out | Out-Null
[void]$proc.Start(); $proc.BeginOutputReadLine(); $proc.BeginErrorReadLine()
"started pid $($proc.Id): $($psi.Arguments)" | Set-Content $Log -Encoding utf8

$deadline = (Get-Date).AddSeconds($Seconds)
while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
    Start-Sleep 2
    $line = $null
    $batch = @(); while ($out.TryDequeue([ref]$line)) { $batch += $line }
    if ($batch) { $batch | Add-Content $Log -Encoding utf8 }
}
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force; "stopped after $Seconds s" | Add-Content $Log }
else { "exited by itself, code $($proc.ExitCode)" | Add-Content $Log }
Start-Sleep 2
$line = $null; while ($out.TryDequeue([ref]$line)) { $line | Add-Content $Log -Encoding utf8 }
