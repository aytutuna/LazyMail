# Starts the fixture build of the app on a demo account that reports each key state the Devices page
# has to handle, and the Ready state, opens Settings > Devices and checks the message, which buttons show
# and whether the device list is there.
# Run with Windows PowerShell 5.1:
#   powershell windows/devices.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 30]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 30
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

$auto = [Windows.Automation.AutomationElement]
$scope = [Windows.Automation.TreeScope]

function Find-ById($root, [string] $id) {
    $root.FindFirst($scope::Descendants, (New-Object Windows.Automation.PropertyCondition($auto::AutomationIdProperty, $id)))
}

function Find-Until([scriptblock] $look, [int] $seconds) {
    $deadline = (Get-Date).AddSeconds($seconds)
    do {
        $found = & $look
        if (-not $found) { Start-Sleep -Milliseconds 300 }
    } while (-not $found -and (Get-Date) -lt $deadline)
    $found
}

function Has-Button($window, [string] $name) {
    $named = New-Object Windows.Automation.PropertyCondition($auto::NameProperty, $name)
    $button = New-Object Windows.Automation.PropertyCondition($auto::ControlTypeProperty, [Windows.Automation.ControlType]::Button)
    [bool] $window.FindFirst($scope::Descendants, (New-Object Windows.Automation.AndCondition($named, $button)))
}

# The fixture build adds a look-alike device, one with no record and two flagged requests to the list.
$env:ALAZY_FIXTURE_NOTICES = '1'
$warnings = 'Another device has the same name. Check which one is yours*', 'This device wrote to the settings folder but has no record there*',
    'Another request has the same name*', 'You removed this device earlier. If it was lost or stolen, do not allow it.'

$all = 'Set up again', 'Ask my other devices', 'Recover', 'Start a new key', 'Make a new recovery code'
$cases = @(
    @{ State = 'NoKey'; Text = 'This device does not have the settings key yet*'; Shows = 'Set up again', 'Ask my other devices', 'Recover', 'Start a new key' },
    @{ State = 'NeedsRejoin'; Text = 'Another device changed the settings key*'; Shows = 'Ask my other devices', 'Recover', 'Start a new key' },
    @{ State = 'KeyConflict'; Text = 'Two devices started a new key*'; Shows = 'Recover', 'Start a new key'; Lists = $true },
    @{ State = 'Ready'; Text = 'Settings are shared through your mailbox*'; Shows = 'Make a new recovery code'; Lists = $true; Warns = $true }
)

foreach ($case in $cases) {
    $local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-devices-" + [guid]::NewGuid())
    New-Item -ItemType Directory $local | Out-Null
    $env:LOCALAPPDATA = $local
    $env:ALAZY_FIXTURE_SETTINGS_STATE = $case.State
    $keyTarget = "Alazy:$local\Alazy"
    $process = Start-Process $Exe -PassThru
    try {
        # The fixture build also opens a small tools window, so the main one is found by its title.
        $mine = New-Object Windows.Automation.PropertyCondition($auto::ProcessIdProperty, $process.Id)
        $main = New-Object Windows.Automation.PropertyCondition($auto::NameProperty, 'Alazy')
        $window = Find-Until {
            if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode)" }
            $auto::RootElement.FindFirst($scope::Children, (New-Object Windows.Automation.AndCondition($mine, $main)))
        } $Seconds
        if (-not $window) { throw "no window for $($case.State)" }
        $gear = Find-Until { Find-ById $window 'SettingsButton' } $Seconds
        if (-not $gear) { throw 'the gear button was not found' }
        $gear.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()

        $pidIs = New-Object Windows.Automation.PropertyCondition($auto::ProcessIdProperty, $process.Id)
        $titled = New-Object Windows.Automation.PropertyCondition($auto::NameProperty, 'Settings')
        $settings = Find-Until { $auto::RootElement.FindFirst($scope::Children, (New-Object Windows.Automation.AndCondition($pidIs, $titled))) } $Seconds
        if (-not $settings) { throw 'the Settings window did not open' }

        $named = New-Object Windows.Automation.PropertyCondition($auto::NameProperty, 'Devices')
        $entry = New-Object Windows.Automation.PropertyCondition($auto::ControlTypeProperty, [Windows.Automation.ControlType]::ListItem)
        $item = Find-Until { $settings.FindFirst($scope::Descendants, (New-Object Windows.Automation.AndCondition($named, $entry))) } $Seconds
        if (-not $item) { throw "no Devices section for $($case.State)" }
        $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()

        $state = Find-Until { Find-ById $settings 'DevicesState' } $Seconds
        if (-not $state) { throw "Devices shows no state message for $($case.State)" }
        if ($state.Current.Name -notlike $case.Text) { throw "$($case.State): the message is '$($state.Current.Name)'" }
        foreach ($name in $all) {
            $want = $case.Shows -contains $name
            if ((Has-Button $settings $name) -ne $want) { throw "$($case.State): the '$name' button should be $(if ($want) { 'shown' } else { 'hidden' })" }
        }
        # Only the states that list devices name this one.
        $listed = [bool] $settings.FindFirst($scope::Descendants, (New-Object Windows.Automation.PropertyCondition($auto::NameProperty, "$([Environment]::MachineName) (this device)")))
        if ($listed -ne [bool] $case.Lists) { throw "$($case.State): the device list should be $(if ($case.Lists) { 'shown' } else { 'hidden' })" }
        if ($case.Warns) {
            $text = [Windows.Automation.ControlType]::Text
            $names = $settings.FindAll($scope::Descendants, (New-Object Windows.Automation.PropertyCondition($auto::ControlTypeProperty, $text))) |
                ForEach-Object { $_.Current.Name }
            foreach ($warning in $warnings) {
                if (-not ($names | Where-Object { $_ -like $warning })) { throw "$($case.State): no warning like '$warning'" }
            }
        }
        Write-Host "$($case.State): the message and the buttons are right"
    } finally {
        if (-not $process.HasExited) {
            [void]$process.CloseMainWindow()
            if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
        }
        cmdkey /delete:$keyTarget | Out-Null
        Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
    }
}
exit 0
