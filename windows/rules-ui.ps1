# Drives the Rules and Undo pages of the fixture build through UI Automation: a rule is made,
# edited, turned off and on and removed, runs on mail that arrives, and the Undo page lists what
# the person, the organizer and the rule did and puts one of each back. The fixture build has a
# demo account with generated mail, so no mail server is needed.
# Run with Windows PowerShell 5.1.
#   powershell windows/rules-ui.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 120]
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

$real = $env:LOCALAPPDATA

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


function Set-Text($element, [string] $value) {
    $element.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($value)
}

function Dialog-Text($window, [string] $pattern) {
    Wait-Until { Text-Like $window $pattern } "a dialog saying '$pattern'" 30
}

function Open-Page($window, [string] $entry, [string] $ready) {
    $item = Wait-Until {
        $named = Condition $AE::NameProperty $entry
        $kind = Condition $AE::ControlTypeProperty $ControlType::RadioButton
        $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition($named, $kind)))
    } "the $entry entry of the left rail" 60
    $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until { By-Id $window $ready } "the $entry page" 30 | Out-Null
}

function All-Ids($window, [string] $id) {
    $all = $window.FindAll($Descendants, (Condition $AE::AutomationIdProperty $id))
    @(foreach ($element in $all) { $element })
}

function Toggle-It($element) { $element.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle() }

$run = Start-Fixture 'local'
try {
    $window = Wait-Until { Window-Named $run.Process 'Alazy' } 'the main window' 60
    $fixture = Wait-Until { Window-Named $run.Process 'Fixture tools' } 'the fixture tools window' 60

    # The organizer makes a run of moves, which the Undo page lists later.
    Open-Page $window 'Organize' 'OrganizeLook'
    Press-Id $window 'OrganizeLook'
    Wait-Until { $t = Text-Of $window 'OrganizeLookResult'; if ($t -match 'senders sorted') { $t } } 'the look to finish' | Out-Null
    Press-Id $window 'OrganizeLabel'
    Wait-Until { $t = Text-Of $window 'OrganizeLabelResult'; if ($t -match '^Labelled \d+ messages') { $t } } 'the labels' | Out-Null
    Press-Id $window 'OrganizeMove'
    Dialog-Text $window '^\d+ messages will move into \d+ folders' | Out-Null
    Press $window 'Move'
    Wait-Until { $t = Text-Of $window 'OrganizeMoveResult'; if ($t -match '^Moved (\d+)') { $t } } 'the moves' | Out-Null
    Write-Host "organizer: $(Text-Of $window 'OrganizeMoveResult')"

    # A rule that is missing things says so and stays open.
    Open-Page $window 'Rules' 'RulesNew'
    Wait-Until { By-Id $window 'RulesNone' } 'the empty rule list' 30 | Out-Null
    Press-Id $window 'RulesNew'
    Wait-Until { By-Id $window 'RuleName' } 'the rule form' 30 | Out-Null
    Press $window 'Save'
    Dialog-Text $window '^Give the rule a name' | Out-Null
    Set-Text (By-Id $window 'RuleName') 'Flag everything'
    Press $window 'Save'
    Dialog-Text $window '^Choose at least one thing to look for' | Out-Null
    Set-Text (By-Id $window 'RuleFrom') '@'
    Press $window 'Save'
    Dialog-Text $window '^Choose at least one thing to do' | Out-Null
    Toggle-It (By-Id $window 'RuleDoFlag')
    Press $window 'Save'
    Wait-Until { Text-Like $window '^Flag everything$' } 'the saved rule in the list' 30 | Out-Null
    if (-not (Text-Like $window '^If from @: flag')) { throw 'the rule list does not say what the rule does' }

    # Turn off and on, edit, then leave it on to run.
    Press $window 'Turn off Flag everything'
    Wait-Until { Text-Like $window '^Flag everything \(off\)' } 'the rule to show as off' 30 | Out-Null
    Press $window 'Turn on Flag everything'
    Wait-Until { Text-Like $window '^Flag everything$' } 'the rule to show as on' 30 | Out-Null
    Press $window 'Edit Flag everything'
    Wait-Until { By-Id $window 'RuleName' } 'the edit form' 30 | Out-Null
    Set-Text (By-Id $window 'RuleName') 'Flag all'
    Press $window 'Save'
    Wait-Until { Text-Like $window '^Flag all$' } 'the renamed rule' 30 | Out-Null

    # An account without a mail server cannot run rules there.
    if ((By-Id $window 'RulesServerPlan').Current.IsEnabled) { throw 'the server plan is on for an account with no server' }

    # New mail runs the rule. The core allows one pass every 30 seconds, and the first pass only
    # marks where the Inbox stands, so mail is added until a row appears.
    $seed = Wait-Until { By-Id $fixture 'FixtureSeedMore' } 'the seed button' 30
    $count = Wait-Until { By-Id $fixture 'FixtureCountRuleRows' } 'the rule row button' 30
    $rows = 0
    for ($try = 0; $try -lt 4 -and $rows -eq 0; $try++) {
        Invoke-It $seed
        $until = (Get-Date).AddSeconds(45)
        while ($rows -eq 0 -and (Get-Date) -lt $until) {
            Start-Sleep -Seconds 5
            Invoke-It $count
            Start-Sleep -Milliseconds 700
            if ((Text-Of $fixture 'FixtureRuleRows') -match '^Rule rows: (\d+)$') { $rows = [int]$Matches[1] }
        }
    }
    if ($rows -eq 0) { throw 'the rule never changed any mail' }
    Write-Host "the rule made $rows undo rows"

    # Two things the person did.
    Invoke-It (Wait-Until { By-Id $fixture 'FixtureMoveOne' } 'the move button' 30)
    Invoke-It (Wait-Until { By-Id $fixture 'FixtureLabelOne' } 'the label button' 30)
    Start-Sleep -Seconds 2

    # The Undo page lists the three kinds and puts one of each back.
    Open-Page $window 'Undo' 'UndoOwn'
    foreach ($pattern in '^The organizer made \d+ moves? and \d+ labels?', '^A rule changed whether a message is read or flagged', '^You moved a message', '^You put a label on a message') {
        Wait-Until { Text-Like $window $pattern } "an Undo line like '$pattern'" 30 | Out-Null
    }
    foreach ($kind in 'UndoOwn', 'UndoRule', 'UndoOrganizer') {
        $before = (All-Ids $window $kind).Count
        if ($before -eq 0) { throw "no $kind button on the Undo page" }
        Invoke-It (All-Ids $window $kind)[0]
        Wait-Until { if ((All-Ids $window $kind).Count -lt $before) { $true } } "a $kind line to be put back" 60 | Out-Null
        Wait-Until { $t = Text-Of $window 'UndoStatus'; if ($t -match '^Put back') { $t } } "the $kind status" 30 | Out-Null
        Write-Host "$kind : $(Text-Of $window 'UndoStatus')"
    }
    # The person's second change is still listed until it is put back too.
    Invoke-It (All-Ids $window 'UndoOwn')[0]
    Wait-Until { if ((All-Ids $window 'UndoOwn').Count -eq 0) { $true } } 'the person''s changes to be put back' 60 | Out-Null

    # Removing a rule asks first.
    Open-Page $window 'Rules' 'RulesNew'
    Press $window 'Remove Flag all'
    Dialog-Text $window '^The rule stops running' | Out-Null
    Press $window 'Remove'
    Wait-Until { By-Id $window 'RulesNone' } 'the rule list to be empty' 30 | Out-Null
} finally {
    Stop-Fixture $run
}
$env:LOCALAPPDATA = $real
exit 0
