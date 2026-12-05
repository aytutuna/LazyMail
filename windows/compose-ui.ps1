# Drives compose on the fixture build through UI Automation: HTML pasted into the editor reaches it
# cleaned, a message typed in the demo account's compose window is sent into the Outbox, where it
# shows as Queued (the demo account has no server, so it would fail once the Outbox ran), and the
# Outbox can take it out again. The send itself, SMTP to Sent, is covered by the core tests.
# Run with Windows PowerShell 5.1.
#   powershell windows/compose-ui.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 90]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 90
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [Windows.Automation.AutomationElement]
$Descendants = [Windows.Automation.TreeScope]::Descendants
$ControlType = [Windows.Automation.ControlType]

function Condition($property, $value) { New-Object Windows.Automation.PropertyCondition($property, $value) }

# The last of what the test build logged when the app died.
function Crash-Note {
    $text = if (Test-Path $script:crash) { Get-Content $script:crash -Raw -ErrorAction SilentlyContinue } else { 'no crash note' }
    if ($text.Length -gt 7000) { $text = $text.Substring($text.Length - 7000) }
    $text
}

function Wait-Until([scriptblock] $find, [string] $what, [int] $timeout = $Seconds) {
    $deadline = (Get-Date).AddSeconds($timeout)
    do {
        $found = & $find
        if ($found) { return $found }
        if ($script:process -and $script:process.HasExited) { throw "the app exited with code $($script:process.ExitCode) while waiting for ${what}: $(Crash-Note)" }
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

function Invoke-It($element) { $element.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }

function Press-Id($window, [string] $id) {
    $button = Wait-Until { By-Id $window $id } "the control $id" 30
    Wait-Until { if ($button.Current.IsEnabled) { $true } } "$id to be enabled" 30 | Out-Null
    Invoke-It $button
}

# The Outbox rows whose name matches; the name is the subject and the status.
function Outbox-Rows($window, [string] $pattern) {
    $all = $window.FindAll($Descendants, (Condition $AE::AutomationIdProperty 'OutboxRow'))
    @(foreach ($row in $all) { if ($row.Current.Name -match $pattern) { $row } })
}

function Set-Text($element, [string] $value) {
    $element.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($value)
}

# An empty status line is not in the tree at all.
function Status-Of($window) { $e = By-Id $window 'ComposeStatus'; if ($e) { $e.Current.Name } else { '' } }

# A text box, or what the window holds instead when it is missing.
function Field($window, [string] $id) {
    # A lookup can miss for an instant while the window updates, so it is tried for a few seconds.
    $found = $null
    $until = (Get-Date).AddSeconds(10)
    while (-not $found -and (Get-Date) -lt $until) { $found = By-Id $window $id; if (-not $found) { Start-Sleep -Milliseconds 300 } }
    if (-not $found) {
        $edits = $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Edit))
        $seen = @(foreach ($e in $edits) { "$($e.Current.AutomationId)=$($e.Current.Name)" }) -join ', '
        throw "no control $id; the edit boxes are: $seen"
    }
    $found
}

# What the text boxes of a window hold, for a failure message.
function Edit-Values($window) {
    $edits = $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Edit))
    (@(foreach ($e in $edits) {
        $p = $null
        if ($e.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { "$($e.Current.AutomationId)='$($p.Current.Value)'" }
    }) -join ', ')
}

function Value-Of($window, [string] $id) {
    (By-Id $window $id).GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value
}

$local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-compose-" + [guid]::NewGuid())
New-Item -ItemType Directory $local | Out-Null
$env:LOCALAPPDATA = $local
$crash = Join-Path ([IO.Path]::GetTempPath()) 'alazy-crash.txt'
Remove-Item $crash -ErrorAction SilentlyContinue
$process = Start-Process $Exe -ArgumentList '--fixture', 'local' -PassThru
try {
    $main = Wait-Until { Window-Named $process 'Alazy' } 'the main window' 60

    # Ctrl+N and the rail button both open compose; the button is used here.
    $button = Wait-Until { By-Name $main 'New mail' $ControlType::Button } 'the New mail button' 60
    # The first click can come before the demo account exists, and then nothing opens; click again.
    $compose = $null
    $deadline = (Get-Date).AddSeconds(60)
    while (-not $compose -and (Get-Date) -lt $deadline) {
        if ($process.HasExited) { $why = if (Test-Path $crash) { (Get-Content $crash -Raw -ErrorAction SilentlyContinue) } else { 'no crash note' }
            if ($why.Length -gt 7000) { $why = $why.Substring($why.Length - 7000) }
            throw "the app exited with code $($process.ExitCode) after New mail: $why" }
        Invoke-It $button
        $try = (Get-Date).AddSeconds(8)
        while (-not $compose -and (Get-Date) -lt $try) {
            $compose = Window-Named $process 'New message'
            Start-Sleep -Milliseconds 300
        }
    }
    if (-not $compose) {
        $names = $AE::RootElement.FindAll([Windows.Automation.TreeScope]::Children, (Condition $AE::ProcessIdProperty $process.Id)) | ForEach-Object { $_.Current.Name }
        throw "no compose window; the app has these windows: $($names -join ', ')"
    }
    Write-Host 'compose window open'

    # Pasted HTML goes through the page's own paste handler to the core's cleaner and back. The page
    # may still be loading, so paste again until the words show up.
    $html = ''
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ($html -notmatch 'visible words' -and (Get-Date) -lt $deadline) {
        Press-Id $compose 'FixturePasteHtml'
        Start-Sleep -Milliseconds 1500
        Press-Id $compose 'FixtureReadEditor'
        Start-Sleep -Milliseconds 800
        $html = Value-Of $compose 'FixtureEditorHtml'
    }
    Write-Host "editor holds: $html"
    if ($html -notmatch 'visible words') { throw 'the pasted words never reached the editor' }
    if ($html -notmatch 'a link') { throw 'the pasted link text is missing' }
    foreach ($bad in '<script', 'alert', '<style', 'color: red', 'tracker.example', 'src=') {
        if ($html.IndexOf($bad, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "the pasted '$bad' reached the editor: $html" }
    }

    Set-Text (Field $compose 'ComposeTo') 'ann@example.test, bob@example.test'
    Set-Text (Field $compose 'ComposeSubject') 'Plan for Friday'
    # The draft is saved on its own a few seconds after the last change.
    try {
        $saved = Wait-Until { $t = (Status-Of $compose); if ($t) { $t } } 'a note about the autosaved draft' 40
    } catch {
        $texts = $compose.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text)) | ForEach-Object { "$($_.Current.AutomationId)=$($_.Current.Name)" }
        $values = Edit-Values $compose
        throw "$($_.Exception.Message); the texts in the window: $($texts -join ' | '); the boxes: $values; the app's note: $(Crash-Note)"
    }
    Write-Host "status: $saved"
    if ($saved -notmatch '^Draft saved at') { throw "the draft was not saved: $saved" }

    # A bad address is refused with the reason, and nothing is sent.
    Set-Text (Field $compose 'ComposeTo') 'not an address'
    Press-Id $compose 'ComposeSend'
    Wait-Until { $t = (Status-Of $compose); if ($t -match 'is not an email address') { $t } } 'the bad address note' 30 | Out-Null
    Set-Text (Field $compose 'ComposeTo') 'ann@example.test, bob@example.test'

    Press-Id $compose 'ComposeSend'
    Wait-Until { if (-not (Window-Named $process 'Plan for Friday')) { $true } } 'the compose window to close after sending' 30 | Out-Null
    Write-Host 'sent'

    Invoke-It (Wait-Until { By-Name $main 'Outbox' $ControlType::Button } 'the Outbox button' 30)
    $outbox = Wait-Until { Window-Named $process 'Outbox' } 'the Outbox window' 30
    # Queued, or Failed once the demo account's Outbox has run: it has no server to send through.
    $rows = Wait-Until { $r = Outbox-Rows $outbox '^Plan for Friday, (Queued|Failed)$'; if ($r.Count -gt 0) { $r } } 'the message in the Outbox' 30
    Write-Host "outbox row: $($rows[0].Current.Name)"
    if ($rows.Count -ne 1) { throw "expected one Outbox row, found $($rows.Count)" }
    if (-not (Wait-Until { By-Name $outbox 'Remove Plan for Friday' $ControlType::Button } 'the Remove button' 10)) { throw 'no Remove button' }

    # Removing asks first; Cancel keeps the message.
    Invoke-It (By-Name $outbox 'Remove Plan for Friday' $ControlType::Button)
    Wait-Until { By-Name $outbox 'Cancel' $ControlType::Button } 'the question before removing' 30 | Out-Null
    Invoke-It (By-Name $outbox 'Cancel' $ControlType::Button)
    Start-Sleep -Seconds 1
    if ((Outbox-Rows $outbox 'Plan for Friday').Count -ne 1) { throw 'the message left the Outbox after Cancel' }
    Invoke-It (Wait-Until { By-Name $outbox 'Remove Plan for Friday' $ControlType::Button } 'the Remove button again' 30)
    Invoke-It (Wait-Until { By-Name $outbox 'Remove' $ControlType::Button } 'the Remove answer' 30)
    Wait-Until { if ((Outbox-Rows $outbox 'Plan for Friday').Count -eq 0) { $true } } 'the message to leave the Outbox' 30 | Out-Null
    Write-Host 'removed from the Outbox'

    # A message whose draft cannot be saved is not lost on closing: the window asks first.
    Invoke-It (By-Name $main 'New mail' $ControlType::Button)
    $second = Wait-Until { Window-Named $process 'New message' } 'a second compose window' 30
    Press-Id $second 'FixtureFailSaves'
    Set-Text (Field $second 'ComposeTo') 'ann@example.test'
    Set-Text (Field $second 'ComposeSubject') 'Kept on closing'
    $second = Wait-Until { Window-Named $process 'Kept on closing' } 'the compose window to take its subject as title' 30
    $second.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
    try {
        Wait-Until { By-Name $second 'Save again' $ControlType::Button } 'the question about the unsaved draft' 30 | Out-Null
    } catch {
        $names = $process.Id | ForEach-Object { $AE::RootElement.FindAll([Windows.Automation.TreeScope]::Children, (Condition $AE::ProcessIdProperty $process.Id)) } | ForEach-Object { $_.Current.Name }
        $items = $second.FindAll($Descendants, [Windows.Automation.Condition]::TrueCondition) | ForEach-Object { "$($_.Current.AutomationId)=$($_.Current.Name)" }
        throw "$($_.Exception.Message); windows: $($names -join ', '); status: $(Status-Of $second); the window holds: $($items -join ' | '); the app's note: $(Crash-Note)"
    }
    Write-Host 'asked before closing'
    Invoke-It (By-Name $second 'Cancel' $ControlType::Button)
    Start-Sleep -Seconds 1
    if (-not (Window-Named $process 'Kept on closing')) { throw 'the compose window closed after Cancel' }
    if ((Value-Of $second 'ComposeSubject') -ne 'Kept on closing') { throw 'the subject was lost after Cancel' }
    Write-Host 'kept open after Cancel'
    $second.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
    Invoke-It (Wait-Until { By-Name $second 'Close without saving' $ControlType::Button } 'the Close without saving button' 30)
    Wait-Until { if (-not (Window-Named $process 'Kept on closing')) { $true } } 'the compose window to close' 30 | Out-Null
    Write-Host 'closed without saving'

    # With the paste setting on, pasted HTML arrives as the plain text from the same clipboard. The page
    # may still be loading when the switch is pressed, so the first pastes can still arrive as HTML;
    # once a plain paste shows, one more must add only its text.
    Invoke-It (By-Name $main 'New mail' $ControlType::Button)
    $third = Wait-Until { Window-Named $process 'New message' } 'a compose window for the plain paste' 30
    function Paste-Again($window) {
        Press-Id $window 'FixturePastePlain'
        Start-Sleep -Seconds 2
        Press-Id $window 'FixturePasteHtml'
        Start-Sleep -Milliseconds 1500
        Press-Id $window 'FixtureReadEditor'
        Start-Sleep -Milliseconds 800
        Value-Of $window 'FixtureEditorHtml'
    }
    $plainText = ''
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ($plainText -notmatch 'plain words' -and (Get-Date) -lt $deadline) { $plainText = Paste-Again $third }
    if ($plainText -notmatch 'plain words') { throw 'the plain text never reached the editor' }
    $before = [regex]::Matches($plainText, 'visible words').Count
    $plainText = Paste-Again $third
    Write-Host "editor holds: $plainText"
    if ([regex]::Matches($plainText, 'visible words').Count -ne $before) { throw "pasting as plain text still kept the HTML: $plainText" }
    if ([regex]::Matches($plainText, 'plain words').Count -lt 2) { throw "the second plain paste is missing: $plainText" }
    $third.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
    Wait-Until { if (-not (Window-Named $process 'New message')) { $true } } 'the plain paste window to close' 30 | Out-Null
} finally {
    if (-not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
    cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
    Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
}
