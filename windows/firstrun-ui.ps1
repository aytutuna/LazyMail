# Drives the first run of the fixture build through UI Automation on a data folder with no account:
# the steps in the order of section 23, the demo account standing in for a mail server, what each
# answer leaves in the device settings file, Later leaving AI and Organize out, and a mailbox that
# needs the join step or whose settings could not be set up.
# Run with Windows PowerShell 5.1.
#   powershell windows/firstrun-ui.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 60]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 60
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [Windows.Automation.AutomationElement]
$Descendants = [Windows.Automation.TreeScope]::Descendants
$ControlType = [Windows.Automation.ControlType]

function Condition($property, $value) { New-Object Windows.Automation.PropertyCondition($property, $value) }

function Wait-Until([scriptblock] $find, [string] $what, [int] $timeout = $Seconds) {
    $deadline = (Get-Date).AddSeconds($timeout)
    do {
        $found = & $find
        if ($found) { return $found }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    throw "timed out after $timeout seconds waiting for $what"
}

function Window-Named([System.Diagnostics.Process] $process, [string] $title) {
    $both = New-Object Windows.Automation.AndCondition(
        (Condition $AE::ProcessIdProperty $process.Id), (Condition $AE::NameProperty $title))
    $AE::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
}

function By-Id($window, [string] $id) { $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty $id)) }

function By-Name($window, [string] $name, $type = $null) {
    $condition = Condition $AE::NameProperty $name
    if ($type) { $condition = New-Object Windows.Automation.AndCondition($condition, (Condition $AE::ControlTypeProperty $type)) }
    $window.FindFirst($Descendants, $condition)
}

function Text-Like($window, [string] $pattern) {
    $all = $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))
    foreach ($element in $all) { if ($element.Current.Name -match $pattern) { return $element } }
}

function Press($window, [string] $name) {
    $button = Wait-Until { By-Name $window $name $ControlType::Button } "the button '$name'" 30
    $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# The step on screen is the section title, which the first-run steps share with Settings.
function Wait-Step($window, [string] $title) {
    Wait-Until { $t = By-Id $window 'SectionTitle'; if ($t -and $t.Current.Name -eq $title -and $t.Current.ItemStatus -eq 'loaded') { $t } } "the step '$title'" | Out-Null
    Write-Host "step: $title"
}

function Pick($window, [string] $name) {
    $radio = Wait-Until { By-Name $window $name $ControlType::RadioButton } "the option '$name'" 30
    $radio.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
}

function Start-Fresh([string] $outcome) {
    $local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-firstrun-" + [guid]::NewGuid())
    New-Item -ItemType Directory $local | Out-Null
    $env:LOCALAPPDATA = $local
    $env:ALAZY_FIXTURE_FIRSTRUN = $outcome
    $process = Start-Process $Exe -ArgumentList '--fixture', 'local', '--fresh' -PassThru
    $window = Wait-Until { if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode)" }; Window-Named $process 'Alazy' } 'the main window' 60
    [pscustomobject]@{ Process = $process; Window = $window; Local = $local; KeyTarget = "Alazy:$local\Alazy" }
}

Add-Type -Namespace Fresh -Name Tray -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr FindWindowEx(System.IntPtr parent, System.IntPtr after, string cls, string title);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool PostMessage(System.IntPtr window, uint message, System.IntPtr wParam, System.IntPtr lParam);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(System.IntPtr window, out int process);
'@

# With the tray on, closing the window only hides it, so the app is quit the way the tray menu does
# (WM_COMMAND 3 to the tray's window); the window close and the kill are for a run with no tray.
function Stop-Fresh($run) {
    $process = $run.Process
    if ($process.HasExited) { return }
    $tray = [Fresh.Tray]::FindWindowEx([IntPtr]::Zero, [IntPtr]::Zero, 'AlazyTray', [NullString]::Value)
    $owner = 0
    if ($tray -ne [IntPtr]::Zero) { [void][Fresh.Tray]::GetWindowThreadProcessId($tray, [ref]$owner) }
    if ($owner -eq $process.Id -and [Fresh.Tray]::PostMessage($tray, 0x111, [IntPtr]3, [IntPtr]::Zero) -and $process.WaitForExit(5000)) { return }
    [void]$process.CloseMainWindow()
    if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
}

function Clean-Up($run) {
    cmdkey /delete:$run.KeyTarget | Out-Null
    Remove-Item $run.Local -Recurse -Force -ErrorAction SilentlyContinue
}

function Kept($run) { Get-Content (Join-Path $run.Local 'Alazy\device.json') -Raw | ConvertFrom-Json }

function Expect($actual, $wanted, [string] $what) {
    if ($actual -ne $wanted) { throw "$what is '$actual', not '$wanted'" }
}

# Every step in order, the defaults answered.
$run = Start-Fresh 'created'
try {
    $window = $run.Window
    Wait-Step $window 'Welcome to Alazy'
    if (-not (Text-Like $window '^No Alazy server keeps your mail')) { throw 'the welcome step shows no promises' }
    Press $window 'Get started'
    Wait-Step $window 'Choose how AI works'
    $hosted = Wait-Until { By-Name $window 'Use hosted AI' $ControlType::RadioButton } 'the hosted option' 30
    if (-not $hosted.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected) { throw 'hosted AI is not the default' }
    if (-not (Text-Like $window "Claude Haiku 5\.5")) { throw 'the hosted notice does not name who receives the text' }
    Press $window 'Continue'
    Wait-Step $window 'Add your mail account'
    Press $window 'Add the demo account'
    Wait-Step $window 'Keep your recovery code'
    if (-not (Text-Like $window '^Recovery code$')) { throw 'the backup step does not show the recovery code of the account' }
    Press $window 'I have kept it'
    Wait-Step $window 'Keep Alazy running'
    Press $window 'Yes, keep it running'
    Wait-Step $window 'Crash reports'
    Press $window 'Do not send'
    Wait-Step $window 'Sort your mail'
    Wait-Until { By-Name $window 'Open Organize' $ControlType::Button } 'Open Organize once the download is over' 30 | Out-Null
    if (Text-Like $window 'still downloading') { throw 'the Organize step still says the mail is downloading' }
    Press $window 'Not now'
    Wait-Until { By-Id $window 'TodayInbox' } 'the inbox card on Today' | Out-Null
    if (By-Id $window 'SectionTitle') { throw 'a first-run step is still on screen after the last one' }
    # The newest demo message carries 30 marks on a letter; its line on the card keeps them in its own box.
    $marked = Wait-Until { Text-Like $window 'stacked marks' } 'the newest thread with its stack of marks on Today' 30
    $card = (By-Id $window 'TodayInbox').Current.BoundingRectangle
    $line = $marked.Current.BoundingRectangle
    if ($line.Height -gt 40 -or $line.Top -lt $card.Top -or $line.Right -gt $window.Current.BoundingRectangle.Right) { throw 'the line with the stack of marks does not stay in its own box on Today' }
    Stop-Fresh $run
    $kept = Kept $run
    Expect $kept.tray $true 'the tray answer'
    Expect $kept.crashReports $false 'the crash reports answer'
    Expect $kept.firstRunDone $true 'firstRunDone'
    Expect $kept.'firstRun.ai' 'Hosted' 'the kept AI choice'
    Write-Host 'the default answers ran every step and were kept on this PC'
} finally {
    Stop-Fresh $run
    Clean-Up $run
}

# Later keeps AI off and leaves Organize out; the other answers are kept as given.
$run = Start-Fresh 'none'
try {
    $window = $run.Window
    Wait-Step $window 'Welcome to Alazy'
    Press $window 'Get started'
    Wait-Step $window 'Choose how AI works'
    Pick $window 'Later'
    Press $window 'Continue'
    Wait-Step $window 'Add your mail account'
    Press $window 'Add the demo account'
    Wait-Step $window 'Keep Alazy running'
    Press $window 'No, quit when I close it'
    Wait-Step $window 'Crash reports'
    Press $window 'Send crash reports'
    Wait-Until { By-Id $window 'TodayInbox' } 'the inbox card on Today' | Out-Null
    if (By-Id $window 'SectionTitle') { throw 'Organize was offered after Later' }
    Stop-Fresh $run
    $kept = Kept $run
    Expect $kept.'firstRun.ai' 'Later' 'the kept AI choice'
    Expect $kept.tray $false 'the tray answer'
    Expect $kept.crashReports $true 'the crash reports answer'
    Expect $kept.firstRunDone $true 'firstRunDone'
    Write-Host 'Later left AI and Organize out and the answers were kept'
} finally {
    Stop-Fresh $run
    Clean-Up $run
}

# The demo account is a second device of a mailbox that already keeps settings, so the core itself sends it to the join step.
$run = Start-Fresh 'mustjoin'
try {
    $window = $run.Window
    Press $window 'Get started'
    Wait-Step $window 'Choose how AI works'
    Press $window 'Continue'
    Wait-Step $window 'Add your mail account'
    Press $window 'Add the demo account'
    Wait-Step $window 'Join your other devices'
    foreach ($name in 'Continue without sync') { Wait-Until { By-Name $window $name $ControlType::Button } "the button '$name'" 30 | Out-Null }
    Press $window 'Continue without sync'
    Wait-Step $window 'Keep Alazy running'
    Write-Host 'a mailbox with settings goes to the join step and can go on without sync'
} finally {
    Stop-Fresh $run
    Clean-Up $run
}

# A setup that failed shows why and offers both ways on.
$run = Start-Fresh 'failed'
try {
    $window = $run.Window
    Press $window 'Get started'
    Wait-Step $window 'Choose how AI works'
    Press $window 'Continue'
    Wait-Step $window 'Add your mail account'
    Press $window 'Add the demo account'
    Wait-Until { Text-Like $window 'the mail server did not answer' } 'the failure text' | Out-Null
    Wait-Until { By-Name $window 'Try again' $ControlType::Button } 'the Try again button' 30 | Out-Null
    Press $window 'Continue without sync'
    Wait-Step $window 'Keep Alazy running'
    Write-Host 'a failed setup shows its reason with both buttons'
} finally {
    Stop-Fresh $run
    Clean-Up $run
}
exit 0
