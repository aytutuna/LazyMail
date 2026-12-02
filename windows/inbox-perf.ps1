# Starts the demo mailbox build with a large mailbox and prints how long the list and the open
# path take on it, as the app itself timed them. A report, not a check.
# Run with Windows PowerShell 5.1.
#   powershell windows/inbox-perf.ps1 -Exe <path to the fixture LazyMail.exe> [-Messages 100000]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Messages = 100000,
    [int] $Seconds = 1500
)

$ErrorActionPreference = 'Stop'
$local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-perf-" + [guid]::NewGuid())
New-Item -ItemType Directory $local | Out-Null
$env:LOCALAPPDATA = $local
$report = Join-Path $local 'perf.txt'
$process = Start-Process $Exe -ArgumentList '--seed', $Messages, '--perf', $report -PassThru
try {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (Test-Path $report)) {
        if ($process.HasExited) { throw "the app stopped with exit code $($process.ExitCode)" }
        if ((Get-Date) -gt $deadline) { throw "no timings after $Seconds seconds" }
        Start-Sleep -Seconds 2
    }
    Start-Sleep -Seconds 1
    Get-Content $report
} finally {
    if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
    Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
}
