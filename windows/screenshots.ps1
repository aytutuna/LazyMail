# Saves a picture of each page of the main window in the light and the dark theme, with the default
# accent and with plum, for a look at the theme in the CI run's artifacts. Settings and its sections
# are added when they exist on main.
# Run with Windows PowerShell 5.1.
#   powershell windows/screenshots.ps1 -Exe <path to LazyMail.exe> -Out <folder>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out,
    [int] $Seconds = 30
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -Namespace Win32 -Name Dpi -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Win32.Dpi]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out | Out-Null

$AE = [Windows.Automation.AutomationElement]
function Find-Item($window, [string] $name) {
    $named = New-Object Windows.Automation.PropertyCondition($AE::NameProperty, $name)
    $entry = New-Object Windows.Automation.PropertyCondition($AE::ControlTypeProperty, [Windows.Automation.ControlType]::RadioButton)
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition($named, $entry)))
}

foreach ($run in @('light', ''), @('dark', ''), @('light', 'plum'), @('dark', 'plum')) {
    $theme, $accent = $run
    $suffix = if ($accent) { "-$accent" } else { '' }
    $local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-shots-" + [guid]::NewGuid())
    New-Item -ItemType Directory $local | Out-Null
    if ($accent) {
        New-Item -ItemType Directory (Join-Path $local 'Alazy') | Out-Null
        Set-Content (Join-Path $local 'Alazy\device.json') "{`"accent`":`"$accent`"}" -Encoding ASCII
    }
    $env:LOCALAPPDATA = $local
    $env:ALAZY_THEME = $theme
    $process = Start-Process $Exe -PassThru
    try {
        $deadline = (Get-Date).AddSeconds($Seconds)
        do {
            Start-Sleep -Milliseconds 500
            if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode)" }
            $process.Refresh()
        } while ($process.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline)
        if ($process.MainWindowHandle -eq 0) { throw 'no window' }
        $window = $AE::FromHandle($process.MainWindowHandle)
        foreach ($page in 'Today', 'Inbox', 'Organize') {
            $item = Find-Item $window $page
            if (-not $item) { throw "the $page entry of the left rail was not found" }
            $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
            Start-Sleep -Seconds 2
            $r = $window.Current.BoundingRectangle
            $bitmap = New-Object System.Drawing.Bitmap([int]$r.Width, [int]$r.Height)
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            $graphics.CopyFromScreen([int]$r.X, [int]$r.Y, 0, 0, $bitmap.Size)
            $bitmap.Save((Join-Path $Out "$page-$theme$suffix.png"))
            $graphics.Dispose()
            $bitmap.Dispose()
        }
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
        Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
    }
}
Remove-Item Env:\ALAZY_THEME
