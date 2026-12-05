# Drives the Organize page of the fixture build through UI Automation: a look, the plan, labels,
# moves and Undo on the Local fixture engine, mail that arrives and is only proposed, and on the
# Cloud fixture engine the notice and the cost that come before any request. The fixture build
# has a demo account with generated mail, so no mail server is needed.
# Run with Windows PowerShell 5.1.
#   powershell windows/organize-ui.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 120]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 120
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

# The first text whose name matches; a regular expression.
function Text-Like($window, [string] $pattern) {
    $all = $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))
    foreach ($element in $all) { if ($element.Current.Name -match $pattern) { return $element } }
}

function Invoke-It($element) { $element.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }

function Press($window, [string] $name) {
    $button = Wait-Until { By-Name $window $name $ControlType::Button } "the button '$name'" 30
    Invoke-It $button
}

function Press-Id($window, [string] $id) {
    $button = Wait-Until { By-Id $window $id } "the control $id" 30
    Wait-Until { if ($button.Current.IsEnabled) { $true } } "$id to be enabled" 30 | Out-Null
    Invoke-It $button
}

function Text-Of($window, [string] $id) { (By-Id $window $id).Current.Name }

function Start-Fixture([string] $engine) {
    $local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-organize-" + [guid]::NewGuid())
    New-Item -ItemType Directory $local | Out-Null
    $env:LOCALAPPDATA = $local
    $process = Start-Process $Exe -ArgumentList '--fixture', $engine -PassThru
    [pscustomobject]@{ Process = $process; Local = $local; KeyTarget = "Alazy:$local\Alazy" }
}

function Stop-Fixture($run) {
    $process = $run.Process
    if (-not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
    cmdkey /delete:$run.KeyTarget | Out-Null
    Remove-Item $run.Local -Recurse -Force -ErrorAction SilentlyContinue
}

function Open-Organize($run) {
    $window = Wait-Until { Window-Named $run.Process 'Alazy' } 'the main window' 60
    $item = Wait-Until {
        $named = Condition $AE::NameProperty 'Organize'
        $entry = Condition $AE::ControlTypeProperty $ControlType::RadioButton
        $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition($named, $entry)))
    } 'the Organize entry of the left rail' 60
    $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until { By-Id $window 'OrganizeLook' } 'the Organize page' 30 | Out-Null
    $window
}

function Check-Boxes($window) {
    $all = $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::CheckBox))
    @(foreach ($box in $all) { $box })
}

function Is-On($box) {
    $box.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq 'On'
}

# The fixture tools window counts the Inbox of the demo account straight from the core.
function Count-Inbox($fixture) {
    Invoke-It (Wait-Until { By-Id $fixture 'FixtureCountInbox' } 'the count button' 30)
    $text = Wait-Until { $t = Text-Of $fixture 'FixtureInboxCount'; if ($t -match '^Inbox: (\d+)$') { [int]$Matches[1] } } 'the Inbox count' 30
    $text
}

function Set-Text($element, [string] $value) {
    $element.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($value)
}

function Expand-It($element) {
    $pattern = $element.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern)
    if ($pattern.Current.ExpandCollapseState -ne 'Expanded') { $pattern.Expand() }
}

function Dialog-Text($window, [string] $pattern) {
    Wait-Until { Text-Like $window $pattern } "a dialog saying '$pattern'" 30
}

$real = $env:LOCALAPPDATA

# The Local fixture engine

$run = Start-Fixture 'local'
try {
    $window = Open-Organize $run
    $engine = Wait-Until { $t = Text-Of $window 'OrganizeEngine'; if ($t -match 'Fixture local') { $t } } 'the engine line' 30
    Write-Host "engine: $engine"

    Press-Id $window 'OrganizeLook'
    Wait-Until { $t = Text-Of $window 'OrganizeLookResult'; if ($t -match 'senders sorted') { $t } } 'the look to finish' | Out-Null
    Write-Host "look: $(Text-Of $window 'OrganizeLookResult')"
    if (-not (Text-Like $window '^Receipts: \d+ senders')) { throw 'the plan shows no Receipts folder' }
    if (-not (Text-Like $window '^Unsure: ')) { throw 'the plan shows no Unsure folder' }
    if (-not (Text-Like $window '^Protected senders \(\d+\)') -and -not (By-Id $window 'OrganizeProtected')) { throw 'the protected list is missing' }

    # An address or domain the person adds is listed and can be taken off again, from its own
    # row and through the box.
    Expand-It (Wait-Until { By-Id $window 'OrganizeProtected' } 'the protected list' 30)
    Set-Text (Wait-Until { By-Id $window 'OrganizeNewProtected' } 'the protect box' 30) 'example.com'
    Press-Id $window 'OrganizeProtect'
    Wait-Until { Text-Like $window '^example\.com: added by you' } 'the added domain in the list' 30 | Out-Null
    Press $window 'Stop protecting example.com'
    Wait-Until { if (-not (Text-Like $window '^example\.com: added by you')) { $true } } 'the added domain to leave the list' 30 | Out-Null
    Set-Text (Wait-Until { By-Id $window 'OrganizeNewProtected' } 'the protect box' 30) 'example.com'
    Press-Id $window 'OrganizeProtect'
    Wait-Until { Text-Like $window '^example\.com: added by you' } 'the added domain again' 30 | Out-Null
    Set-Text (Wait-Until { By-Id $window 'OrganizeNewProtected' } 'the protect box' 30) 'example.com'
    Press-Id $window 'OrganizeUnprotect'
    Wait-Until { if (-not (Text-Like $window '^example\.com: added by you')) { $true } } 'the domain to leave through the box' 30 | Out-Null

    $before = Wait-Until { $t = Text-Of $window 'OrganizeMoveSummary'; if ($t -match '^(\d+) messages would move') { [int]$Matches[1] } } 'the move summary'
    if ($before -le 0) { throw 'the plan has nothing to move' }
    Write-Host "the plan would move $before messages"

    # Labels come first: the move stays off until they are on.
    if ((By-Id $window 'OrganizeMove').Current.IsEnabled) { throw 'Move mail is on before the labels' }
    Press-Id $window 'OrganizeLabel'
    Wait-Until { $t = Text-Of $window 'OrganizeLabelResult'; if ($t -match '^Labelled \d+ messages') { $t } } 'the labels' | Out-Null
    Press-Id $window 'OrganizeSample'
    Wait-Until { $window.FindFirst($Descendants, (Condition $AE::ControlTypeProperty $ControlType::ComboBox)) } 'a sample row' 30 | Out-Null

    Press-Id $window 'OrganizeMove'
    Dialog-Text $window '^\d+ messages will move into \d+ folders' | Out-Null
    Press $window 'Move'
    Wait-Until { $t = Text-Of $window 'OrganizeMoveResult'; if ($t -match '^Moved (\d+)') { $t } } 'the moves' | Out-Null
    Write-Host "moves: $(Text-Of $window 'OrganizeMoveResult')"
    Wait-Until { (Text-Of $window 'OrganizeMoveSummary') -match '^0 messages would move' } 'the plan to be empty after the moves' 30 | Out-Null

    Press-Id $window 'OrganizeUndoAll'
    Dialog-Text $window '^Every move and label' | Out-Null
    Press $window 'Put back'
    Wait-Until { $t = Text-Of $window 'OrganizeMoveResult'; if ($t -match '^Put back (\d+)') { $t } } 'the undo' | Out-Null
    Write-Host "undo: $(Text-Of $window 'OrganizeMoveResult')"
    $after = Wait-Until { $t = Text-Of $window 'OrganizeMoveSummary'; if ($t -match '^(\d+) messages would move') { [int]$Matches[1] } } 'the move summary after the undo'
    if ($after -ne $before) { throw "after the undo $after messages would move, not $before" }

    # New mail gets proposals and nothing moves until they are confirmed.
    $fixture = Wait-Until { Window-Named $run.Process 'Fixture tools' } 'the fixture tools window' 30
    $seed = Wait-Until { By-Id $fixture 'FixtureSeedMore' } 'the seed button' 30
    $inbox0 = Count-Inbox $fixture
    Invoke-It $seed
    # The core allows one pass every 30 seconds, so the pass for this mail may wait for its retry.
    $boxes = Wait-Until { $b = Check-Boxes $window; if ($b.Count -ge 2) { , $b } } 'proposals for the new mail' 150
    $inbox1 = Count-Inbox $fixture
    # Some of the generated mail lands in other folders, so only the direction is certain.
    if ($inbox1 -le $inbox0) { throw "the new mail is not in the Inbox: it went from $inbox0 to $inbox1" }
    Write-Host "proposals: $($boxes.Count), the Inbox went from $inbox0 to $inbox1 and nothing moved"

    # A pass for more mail rebuilds the list and keeps what was unticked.
    $boxes[0].GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
    Invoke-It $seed
    $boxes = Wait-Until { $b = Check-Boxes $window; if ($b.Count -gt $boxes.Count) { , $b } } 'the list to grow with the next mail' 150
    $off = @($boxes | Where-Object { -not (Is-On $_) }).Count
    if ($off -ne 1) { throw "$off proposals are unticked after the pass, not the 1 the person unticked" }
    $inbox2 = Count-Inbox $fixture
    if ($inbox2 -le $inbox1) { throw "mail moved before it was confirmed: the Inbox went from $inbox1 to $inbox2 after more mail arrived" }

    Press-Id $window 'OrganizeConfirmProposals'
    $moved = Wait-Until { $t = Text-Of $window 'OrganizeMoveResult'; if ($t -match '^Moved (\d+)') { [int]$Matches[1] } } 'the confirmed moves'
    Write-Host "confirmed: $(Text-Of $window 'OrganizeMoveResult')"
    if ((Text-Of $window 'OrganizeMoveResult') -notmatch 'Left alone 0 ') { throw 'proposed mail was already gone when it was confirmed' }
    if ($moved -ne $boxes.Count - 1) { throw "$moved messages moved, not the $($boxes.Count - 1) that were ticked" }
    $inbox3 = Count-Inbox $fixture
    if ($inbox3 -ne $inbox2 - $moved) { throw "the Inbox went from $inbox2 to $inbox3 after $moved moves" }
} finally {
    Stop-Fixture $run
}

# Mail that arrives between Label and Move is not moved by Move mail and stays a proposal

$run = Start-Fixture 'local'
try {
    $window = Open-Organize $run
    Wait-Until { (Text-Of $window 'OrganizeEngine') -match 'Fixture local' } 'the engine line' 30 | Out-Null
    Press-Id $window 'OrganizeLook'
    Wait-Until { (Text-Of $window 'OrganizeLookResult') -match 'senders sorted' } 'the look to finish' | Out-Null
    $planned = Wait-Until { $t = Text-Of $window 'OrganizeMoveSummary'; if ($t -match '^(\d+) messages would move') { [int]$Matches[1] } } 'the move summary'
    Press-Id $window 'OrganizeLabel'
    Wait-Until { (Text-Of $window 'OrganizeLabelResult') -match '^Labelled \d+ messages' } 'the labels' | Out-Null

    $fixture = Wait-Until { Window-Named $run.Process 'Fixture tools' } 'the fixture tools window' 30
    $inbox0 = Count-Inbox $fixture
    Invoke-It (Wait-Until { By-Id $fixture 'FixtureSeedMore' } 'the seed button' 30)
    $boxes = Wait-Until { $b = Check-Boxes $window; if ($b.Count -ge 1) { , $b } } 'proposals for the mail that arrived after the labels' 150
    $inbox1 = Count-Inbox $fixture
    if ($inbox1 -le $inbox0) { throw "the new mail is not in the Inbox: it went from $inbox0 to $inbox1" }

    Press-Id $window 'OrganizeMove'
    Dialog-Text $window '^\d+ messages will move into \d+ folders' | Out-Null
    Press $window 'Move'
    $moved = Wait-Until { $t = Text-Of $window 'OrganizeMoveResult'; if ($t -match '^Moved (\d+)') { [int]$Matches[1] } } 'the moves'
    if ($moved -ne $planned) { throw "$moved messages moved, not the $planned the labels were put on" }
    $inbox2 = Count-Inbox $fixture
    if ($inbox2 -ne $inbox1 - $moved) { throw "the Inbox went from $inbox1 to $inbox2 after $moved moves" }
    $left = Wait-Until { $b = Check-Boxes $window; if ($b.Count -ge 1) { $b.Count } } 'the new mail to stay a proposal' 30
    Write-Host "new mail after the labels: $($boxes.Count) proposals, $left after the move"
} finally {
    Stop-Fixture $run
}

# The Cloud fixture engine: nothing is sent until the notice and the cost have been accepted

$run = Start-Fixture 'cloud'
try {
    $window = Open-Organize $run
    Wait-Until { (Text-Of $window 'OrganizeEngine') -match 'Fixture cloud' } 'the engine line' 30 | Out-Null
    $undecided = (Text-Like $window '^Protected and left alone').Current.Name

    Press-Id $window 'OrganizeLook'
    Dialog-Text $window '^To sort the mail of me@demo.test' | Out-Null
    Press $window 'Cancel'
    Start-Sleep -Seconds 2
    if (Text-Of $window 'OrganizeLookResult') { throw 'a look ran after the notice was refused' }

    Press-Id $window 'OrganizeLook'
    Dialog-Text $window '^To sort the mail of me@demo.test' | Out-Null
    Press $window 'Allow'
    $cost = Dialog-Text $window 'would receive the sender, subject and the start of up to \d+ emails?'
    Write-Host "cost notice: $($cost.Current.Name)"
    if ($cost.Current.Name -notmatch 'Fixture cloud' -or $cost.Current.Name -notmatch '\$') { throw 'the cost notice names no recipient or price' }
    Press $window 'Cancel'
    Start-Sleep -Seconds 2
    if (Text-Of $window 'OrganizeLookResult') { throw 'a look ran after the cost was refused' }
    if ((Text-Like $window '^Protected and left alone').Current.Name -ne $undecided) { throw 'the plan changed without a look' }

    # Cancelling the cost took the permission back, so the notice comes again; after that the
    # person's own cloud key shows its cost before every request.
    Press-Id $window 'OrganizeLook'
    Dialog-Text $window '^To sort the mail of me@demo.test' | Out-Null
    Press $window 'Allow'
    Dialog-Text $window 'would receive the sender, subject and the start of up to' | Out-Null
    Press $window 'Start'
    Wait-Until { (Text-Of $window 'OrganizeLookResult') -match 'senders sorted' } 'the look to finish' | Out-Null
    Write-Host "look: $(Text-Of $window 'OrganizeLookResult')"

    # Checking new mail shows the cost too before anything is sent.
    $fixture = Wait-Until { Window-Named $run.Process 'Fixture tools' } 'the fixture tools window' 30
    Invoke-It (Wait-Until { By-Id $fixture 'FixtureSeedMore' } 'the seed button' 30)
    Press-Id $window 'OrganizeCheckNew'
    $cost = Dialog-Text $window 'would receive the sender, subject and the start of up to \d+ emails?'
    Write-Host "propose notice: $($cost.Current.Name)"
    if ($cost.Current.Name -notmatch 'Fixture cloud' -or $cost.Current.Name -notmatch '\$') { throw 'the notice for new mail names no recipient or price' }
    Press $window 'Cancel'
    Start-Sleep -Seconds 2
    if ((Check-Boxes $window).Count -gt 0) { throw 'proposals were made after the cost was refused' }
    Press-Id $window 'OrganizeCheckNew'
    Dialog-Text $window 'would receive the sender, subject and the start of up to \d+ emails?' | Out-Null
    Press $window 'Start'
    Wait-Until { if ((Check-Boxes $window).Count -gt 0) { $true } } 'proposals for the new mail' | Out-Null
} finally {
    Stop-Fixture $run
}
$env:LOCALAPPDATA = $real
exit 0
