# Starts the app and checks the window title, that a clean start opens the first run, that the window is per-monitor v2 DPI aware, the core version from Cargo.toml, that the Inbox page
# opens with no message selected, that the Settings window opens from the gear and from Ctrl+, with
# every section, and that a second launch hands over to the first instead of opening
# another process. Then takes the device key away and checks that the app stops with a message and
# leaves the stored mail alone.
# Run with Windows PowerShell 5.1, which loads UIAutomationClient without extra setup.
#   powershell windows/smoke.ps1 -Exe <path to LazyMail.exe> [-Seconds 30]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 30
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\dpi.ps1"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing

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

# Opens the Inbox page from the left rail and returns the line that says no message is selected.
function Open-Inbox([System.Diagnostics.Process] $process, [int] $seconds) {
    $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
    $named = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, 'Inbox')
    $entry = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::RadioButton)
    $item = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition($named, $entry)))
    if (-not $item) { throw 'the Inbox entry of the left rail was not found' }
    $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    $none = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'NoMessage')
    $deadline = (Get-Date).AddSeconds($seconds)
    do {
        Start-Sleep -Milliseconds 300
        $found = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $none)
    } while (-not $found -and (Get-Date) -lt $deadline)
    $found
}

function Find-ById([Windows.Automation.AutomationElement] $root, [string] $id) {
    $condition = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, $id)
    $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

# The Settings window is a window of its own: it is found among the desktop's windows by process and title.
function Find-SettingsWindow([System.Diagnostics.Process] $process, [int] $seconds) {
    $pidCondition = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $process.Id)
    $named = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, 'Settings')
    $both = New-Object Windows.Automation.AndCondition($pidCondition, $named)
    $deadline = (Get-Date).AddSeconds($seconds)
    do {
        $found = [Windows.Automation.AutomationElement]::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
        if (-not $found) { Start-Sleep -Milliseconds 300 }
    } while (-not $found -and (Get-Date) -lt $deadline)
    $found
}

# Opens every section of the Settings window from its list and checks that its title shows.
function Test-SettingsSections([Windows.Automation.AutomationElement] $window, [int] $seconds) {
    $sections = 'General', 'Accounts', 'Devices', 'AI', 'Organize', 'Mail', 'Notifications', 'Privacy'
    $entry = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::ListItem)
    foreach ($name in $sections) {
        $named = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, $name)
        $deadline = (Get-Date).AddSeconds($seconds)
        do {
            $item = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition($named, $entry)))
            if (-not $item) { Start-Sleep -Milliseconds 300 }
        } while (-not $item -and (Get-Date) -lt $deadline)
        if (-not $item) { throw "the Settings window has no '$name' section" }
        $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
        $deadline = (Get-Date).AddSeconds($seconds)
        do {
            Start-Sleep -Milliseconds 300
            $title = Find-ById $window 'SectionTitle'
        } while ((-not $title -or $title.Current.Name -ne $name) -and (Get-Date) -lt $deadline)
        if (-not $title -or $title.Current.Name -ne $name) { throw "the '$name' section did not open" }
        while ($title.Current.ItemStatus -ne 'loaded' -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
        if ($title.Current.ItemStatus -ne 'loaded') { throw "the '$name' section did not finish loading" }
        $failed = Find-ById $window 'SettingsError'
        if ($failed) { throw "the '$name' section shows an error: $($failed.Current.Name)" }
        if ($name -eq 'Devices') {
            # No account yet, so the settings sync has nothing to run on.
            do {
                Start-Sleep -Milliseconds 300
                $state = Find-ById $window 'DevicesState'
            } while (-not $state -and (Get-Date) -lt $deadline)
            if (-not $state -or $state.Current.Name -notlike 'Add a mail account first*') { throw 'Devices does not say that an account is needed first' }
        }
    }
}

# General is the first section. Picks the plum accent in its list and checks that the choice is
# kept on this PC, in the device settings file of the run's own local folder.
function Test-AccentPicker([Windows.Automation.AutomationElement] $window, [string] $localFolder, [int] $seconds) {
    $deadline = (Get-Date).AddSeconds($seconds)
    do {
        Start-Sleep -Milliseconds 300
        $title = Find-ById $window 'SectionTitle'
    } while ((-not $title -or $title.Current.ItemStatus -ne 'loaded') -and (Get-Date) -lt $deadline)
    if (-not $title -or $title.Current.ItemStatus -ne 'loaded') { throw 'the General section did not finish loading' }
    $name = { param($text) New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, $text) }
    $combo = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition((& $name 'Accent color'),
        (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::ComboBox)))))
    if (-not $combo) { throw 'the accent picker was not found in General' }
    $combo.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $plum = $null
    do {
        Start-Sleep -Milliseconds 300
        $plum = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition((& $name 'Plum'),
            (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::ListItem)))))
    } while (-not $plum -and (Get-Date) -lt $deadline)
    if (-not $plum) { throw 'the accent picker has no Plum entry' }
    $plum.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    $file = Join-Path $localFolder 'Alazy\device.json'
    do {
        Start-Sleep -Milliseconds 300
        $kept = if (Test-Path $file) { (Get-Content $file -Raw | ConvertFrom-Json).accent } else { $null }
    } while ($kept -ne 'plum' -and (Get-Date) -lt $deadline)
    if ($kept -ne 'plum') { throw "the accent kept on this PC is '$kept', not 'plum'" }
}

function Close-Window([Windows.Automation.AutomationElement] $window) {
    $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
}

# Each entry of the left rail is a 58 by 54 tile that fits the 72 wide column; a control's own minimum
# width once made them 120 and cut the labels.
function Test-Rail([System.Diagnostics.Process] $process) {
    $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
    $entry = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::RadioButton)
    $scale = [System.Drawing.Graphics]::FromHwnd([IntPtr]::Zero).DpiX / 96
    $items = $window.FindAll([Windows.Automation.TreeScope]::Descendants, $entry)
    if ($items.Count -ne 3) { throw "the left rail has $($items.Count) entries, not 3" }
    foreach ($item in $items) {
        $width = $item.Current.BoundingRectangle.Width / $scale
        if ($width -gt 72 -or [Math]::Abs($width - 58) -gt 1) { throw "the rail entry '$($item.Current.Name)' is $width wide, not 58" }
    }
    Write-Host 'the rail entries are 58 wide'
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

        $dpi = Get-WindowDpi $process.MainWindowHandle
        Write-Host "the window is $($dpi.Awareness) aware at $($dpi.Dpi) dpi"
        if ($dpi.Awareness -ne 'per-monitor-v2') { throw "the window is $($dpi.Awareness) aware, not per-monitor-v2" }

        # A clean data folder opens on the welcome step of the first run.
        $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
        $deadline = (Get-Date).AddSeconds($Seconds)
        do {
            Start-Sleep -Milliseconds 300
            $step = Find-ById $window 'SectionTitle'
        } while ((-not $step -or $step.Current.Name -ne 'Welcome to Alazy') -and (Get-Date) -lt $deadline)
        if (-not $step -or $step.Current.Name -ne 'Welcome to Alazy') { throw 'a clean start did not open the first run at its welcome step' }
        Write-Host 'a clean start opens the first run at its welcome step'

        $none = Open-Inbox $process $Seconds
        if (-not $none) { throw 'the Inbox page did not open with no message selected' }
        if ($none.Current.Name -ne 'No message selected') { throw "the Inbox page says '$($none.Current.Name)'" }
        Write-Host 'the Inbox page opens with no message selected'
        Test-Rail $process

        # The gear opens Settings.
        $window = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
        $gear = Find-ById $window 'SettingsButton'
        if (-not $gear) { throw 'the gear button was not found' }
        $gear.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
        $settings = Find-SettingsWindow $process $Seconds
        if (-not $settings) { throw 'the gear did not open the Settings window' }
        Test-AccentPicker $settings $local $Seconds
        Write-Host 'the accent picker keeps plum on this PC'
        Test-SettingsSections $settings $Seconds
        Write-Host 'Settings opens from the gear with every section'
        Close-Window $settings

        # Ctrl+, opens it from the keyboard.
        Add-Type -AssemblyName System.Windows.Forms
        Add-Type -Namespace Smoke -Name Native -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr handle);'
        [void][Smoke.Native]::SetForegroundWindow($process.MainWindowHandle)
        $named = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, 'Inbox')
        $radio = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::RadioButton)
        $rail = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.AndCondition($named, $radio)))
        $rail.SetFocus()
        Start-Sleep -Milliseconds 500
        [System.Windows.Forms.SendKeys]::SendWait('^,')
        $settings = Find-SettingsWindow $process $Seconds
        if (-not $settings) { throw 'Ctrl+, did not open the Settings window' }
        Test-SettingsSections $settings $Seconds
        Write-Host 'Settings opens from Ctrl+, with every section'
        Close-Window $settings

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
