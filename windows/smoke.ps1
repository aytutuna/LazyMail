# Starts the app and checks the window title, the core version from Cargo.toml and that a second
# launch hands over to the first instead of opening another process. Then takes the device key away
# and checks that the app stops with a message and leaves the stored mail alone.
# Run with Windows PowerShell 5.1, which loads UIAutomationClient without extra setup.
#   powershell windows/smoke.ps1 -Exe <path to LazyMail.exe> [-Seconds 30]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 30
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

$cargo = Join-Path $PSScriptRoot '..\Cargo.toml'
$section = (Get-Content $cargo -Raw) -split '(?m)^\[workspace\.package\]' | Select-Object -Last 1
if ($section -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'no workspace version in Cargo.toml' }
$expected = $Matches[1]

function Find-Version([System.Diagnostics.Process] $process) {
    $process.Refresh()
    if ($process.MainWindowHandle -eq 0) { return $null }
    $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
    $condition = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'CoreVersion')
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

function Stop-App([System.Diagnostics.Process] $process) {
    if (-not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
}

# The app keeps its data and its device key under the user's local folder, so a folder of its own
# keeps the run away from the real ones.
$local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-smoke-" + [guid]::NewGuid())
New-Item -ItemType Directory $local | Out-Null
$env:LOCALAPPDATA = $local
$keyTarget = "Alazy:$local\Alazy"

try {
    $process = Start-Process $Exe -PassThru
    try {
        $element = $null
        $deadline = (Get-Date).AddSeconds($Seconds)
        do {
            Start-Sleep -Milliseconds 500
            if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode)" }
            $element = Find-Version $process
        } while (-not $element -and (Get-Date) -lt $deadline)
        if (-not $element) { throw "CoreVersion not found in $Seconds seconds; the window is '$($process.MainWindowTitle)'" }
        $found = $element.Current.Name
        Write-Host "window '$($process.MainWindowTitle)' shows core version '$found', Cargo.toml says '$expected'"
        if ($found -ne $expected) { throw 'core version mismatch' }
        if ($process.MainWindowTitle -ne 'Alazy') { throw "the window title is '$($process.MainWindowTitle)', not 'Alazy'" }

        $second = Start-Process $Exe -PassThru
        if (-not $second.WaitForExit(15000)) { $second.Kill(); throw 'a second launch did not hand over and exit' }
        if ($process.HasExited) { throw 'the first copy stopped after a second launch' }
        $running = @(Get-Process | Where-Object { $_.Path -eq $process.Path }).Count
        if ($running -ne 1) { throw "$running copies are running after a second launch" }
        Write-Host 'a second launch handed over to the first'
    } finally {
        Stop-App $process
    }

    $data = Join-Path $local 'Alazy\core'
    $before = @(Get-ChildItem $data -Recurse -File).Count
    if ($before -eq 0) { throw 'the first run stored nothing' }
    cmdkey /delete:$keyTarget | Out-Null
    $process = Start-Process $Exe -PassThru
    try {
        $deadline = (Get-Date).AddSeconds($Seconds)
        do {
            Start-Sleep -Milliseconds 500
            if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode) without its key" }
            $process.Refresh()
        } while ($process.MainWindowTitle -eq '' -and (Get-Date) -lt $deadline)
        if ($process.MainWindowTitle -ne 'Alazy cannot open your mail') { throw "without its key the window is '$($process.MainWindowTitle)'" }
        if ((cmdkey /list:$keyTarget | Out-String) -match 'Target:') { throw 'a new key was made over the stored mail' }
        $after = @(Get-ChildItem $data -Recurse -File).Count
        if ($after -ne $before) { throw "the stored files went from $before to $after" }
        Write-Host 'without its key the app stopped and left the stored mail alone'
    } finally {
        Stop-App $process
    }
} finally {
    cmdkey /delete:$keyTarget | Out-Null
    Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0
