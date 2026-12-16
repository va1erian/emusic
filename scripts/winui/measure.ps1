<#
.SYNOPSIS
  Measures binary size, startup and memory of emusic builds, for the WinUI
  spike (docs/winui3-frontend.md). Same method as docs/perf-baseline.md: one
  process per sample, `--mock` (2,000 tracks), memory read 30 s after start.

.EXAMPLE
  scripts\winui\measure.ps1 -Exe @{ native = 'out\native\emusic.exe'; winui = 'out\winui\emusic.exe' } -Out out\results
#>
param(
    # Label -> path of an emusic.exe to measure.
    [Parameter(Mandatory)] [hashtable] $Exe,
    # Where results.md, results.json and the screenshots go.
    [Parameter(Mandatory)] [string] $Out,
    [int] $Samples = 3,
    [int] $SettleSeconds = 30
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Win {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
}
'@

function Save-Shot([IntPtr] $hwnd, [string] $path) {
    [Win]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 500
    $r = New-Object Win+RECT
    [Win]::GetWindowRect($hwnd, [ref] $r) | Out-Null
    $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
    if ($w -le 0 -or $h -le 0) { return }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}

$rows = @()
foreach ($label in ($Exe.Keys | Sort-Object)) {
    $path = (Resolve-Path $Exe[$label]).Path
    $size = (Get-Item $path).Length
    for ($i = 1; $i -le $Samples; $i++) {
        $log = Join-Path $Out "$label-$i.log"
        $env:RUST_LOG = 'info'
        $start = Get-Date
        $p = Start-Process -FilePath $path -ArgumentList '--mock' -PassThru -RedirectStandardError $log
        $startup = $null
        while (((Get-Date) - $start).TotalSeconds -lt $SettleSeconds) {
            $p.Refresh()
            if ($p.HasExited) { break }
            if (-not $startup -and $p.MainWindowHandle -ne [IntPtr]::Zero) {
                $startup = ((Get-Date) - $start).TotalSeconds
            }
            Start-Sleep -Milliseconds 50
        }
        $p.Refresh()
        if ($p.HasExited) {
            Write-Warning "$label sample $i exited early with code $($p.ExitCode); see $log"
            $rows += [pscustomobject]@{ label = $label; sample = $i; exe_bytes = $size; exited = $p.ExitCode }
            continue
        }
        if ($i -eq 1) { Save-Shot $p.MainWindowHandle (Join-Path $Out "$label.png") }
        $rows += [pscustomobject]@{
            label         = $label
            sample        = $i
            exe_bytes     = $size
            startup_s     = [math]::Round($startup, 2)
            ws_mib        = [math]::Round($p.WorkingSet64 / 1MB, 1)
            private_mib   = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
            peak_ws_mib   = [math]::Round($p.PeakWorkingSet64 / 1MB, 1)
            threads       = $p.Threads.Count
            modules       = $p.Modules.Count
        }
        Stop-Process -Id $p.Id -Force
        Start-Sleep -Seconds 2
    }
}

$rows | ConvertTo-Json | Set-Content (Join-Path $Out 'results.json')

function Median($values) {
    $v = @($values | Where-Object { $_ -ne $null } | Sort-Object)
    if ($v.Count -eq 0) { return 'n/a' }
    $v[[math]::Floor(($v.Count - 1) / 2)]
}

$md = @('| Build | exe (MiB) | Startup to window (s) | Working set (MiB) | Private bytes (MiB) | Peak WS (MiB) | Threads | Modules |',
        '|---|---|---|---|---|---|---|---|')
foreach ($group in ($rows | Group-Object label)) {
    $g = $group.Group
    $md += '| {0} | {1:N2} | {2} | {3} | {4} | {5} | {6} | {7} |' -f $group.Name,
        ($g[0].exe_bytes / 1MB), (Median $g.startup_s), (Median $g.ws_mib),
        (Median $g.private_mib), (Median $g.peak_ws_mib), (Median $g.threads), (Median $g.modules)
}
$md += ''
$md += "Median of $Samples samples, ``--mock``, sampled $SettleSeconds s after start."
$md | Set-Content (Join-Path $Out 'results.md')
$md -join "`n" | Write-Output
