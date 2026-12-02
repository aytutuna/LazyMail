# Drives the Inbox page of the fixture build through UI Automation: the list shows the generated
# conversations, selecting one shows it, a message that is read stops being unread, archive takes
# a conversation out of the Inbox and Undo brings it back, the same by keyboard, delete goes to
# the Trash, and an attachment is offered for saving. An email whose picture lives on the web
# shows how many were blocked, and the listener that serves that picture sees no request until
# Allow images is pressed, then exactly one. The fixture build has a demo account with generated
# mail, so no mail server is needed.
# Run with Windows PowerShell 5.1.
#   powershell windows/inbox-ui.ps1 -Exe <path to the fixture LazyMail.exe> [-Seconds 90]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [int] $Seconds = 90
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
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

function By-Id($window, [string] $id) { $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty $id)) }

function List-Items($window) {
    $list = By-Id $window 'MessageList'
    if (-not $list) { return @() }
    @($list.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::ListItem)))
}

function Item-Like($window, [string] $pattern) {
    foreach ($item in (List-Items $window)) { if ($item.Current.Name -match $pattern) { return $item } }
}

function Select-It($element) { $element.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select() }

function Invoke-Id($window, [string] $id) {
    $button = Wait-Until { By-Id $window $id } "the control $id" 30
    Wait-Until { if ($button.Current.IsEnabled) { $true } } "$id to be enabled" 30 | Out-Null
    $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# A row is found by its subject between the commas of its name, so that a reply to it is not taken for it.
function Row-Pattern([string] $subject) { ', ' + [regex]::Escape($subject) + ', ' }

function Subject-Of([string] $name) { ($name -replace '^Unread, ', '') -split ', ' | Select-Object -Index 1 }

function Check([bool] $ok, [string] $what) {
    if ($ok) { Write-Host "ok: $what" } else { throw "not ok: $what" }
}

$local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-inbox-" + [guid]::NewGuid())
New-Item -ItemType Directory $local | Out-Null
$env:LOCALAPPDATA = $local
# The demo mails point their remote pictures here; any connection to it is a request for one.
$pictures = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, 0)
$pictures.Start()
$env:LAZYMAIL_DEMO_IMAGES = 'http://127.0.0.1:' + $pictures.LocalEndpoint.Port
$process = Start-Process $Exe -ArgumentList '--seed', '60' -PassThru
try {
    $window = Wait-Until {
        $both = New-Object Windows.Automation.AndCondition((Condition $AE::ProcessIdProperty $process.Id), (Condition $AE::NameProperty 'Alazy'))
        $AE::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
    } 'the main window' 60
    $rail = Wait-Until {
        $named = Condition $AE::NameProperty 'Inbox'
        $entry = Condition $AE::ControlTypeProperty $ControlType::RadioButton
        $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition($named, $entry)))
    } 'the Inbox entry of the left rail' 60
    Select-It $rail

    # The list shows the seeded conversations.
    Wait-Until { (List-Items $window).Count -ge 5 } 'the conversations of the demo mailbox' 60 | Out-Null
    Check ((List-Items $window).Count -ge 5) 'the list shows the seeded conversations'
    Check ($null -ne (By-Id $window 'NoMessage')) 'no conversation is open before one is selected'

    # An unread conversation opens and, after a second, counts as read.
    # A conversation of one message, so that the newest one being read is the whole of it.
    $unread = Wait-Until { Item-Like $window '^Unread, [^,()]+, [^,()]+, ' } 'an unread conversation of one message' 30
    $name = $unread.Current.Name
    $subject = Subject-Of $name
    Select-It $unread
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Wait-Until { $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader')) } 'the message line' 30 | Out-Null
    Wait-Until { $window.FindFirst($Descendants, (Condition $AE::NameProperty 'Message')) } 'the message view' 30 | Out-Null
    Check $true 'selecting a conversation shows it in the reading pane'
    Wait-Until { Item-Like $window ('^' + [regex]::Escape(($name -replace '^Unread, ', ''))) } 'the conversation to be marked read' 30 | Out-Null
    Check ($null -eq (Item-Like $window ('^Unread, .*' + [regex]::Escape($subject)))) 'a conversation that was shown for a second is no longer unread'

    # A conversation of two unread messages is read as a whole, not only through its newest one.
    $two = Wait-Until { Item-Like $window '^Unread, .+ \(2\), ' } 'an unread conversation of two messages' 30
    $twoName = $two.Current.Name -replace '^Unread, ', ''
    Select-It $two
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Wait-Until { Item-Like $window ('^' + [regex]::Escape($twoName)) } 'both messages of the conversation to be marked read' 30 | Out-Null
    Check $true 'a conversation of two unread messages is no longer unread after it was shown'

    # Archive takes the conversation out of the Inbox and Undo puts it back.
    $row = Item-Like $window (Row-Pattern $subject)
    Select-It $row
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Invoke-Id $window 'Archive'
    Wait-Until { -not (Item-Like $window (Row-Pattern $subject)) } 'the archived conversation to leave the list' 30 | Out-Null
    Check $true 'archive removes the conversation from the Inbox'
    Invoke-Id $window 'Undo'
    Wait-Until { Item-Like $window (Row-Pattern $subject) } 'the conversation to come back' 30 | Out-Null
    Check $true 'undo brings the archived conversation back'

    # The same with the keyboard: e archives, z undoes.
    $row = Item-Like $window (Row-Pattern $subject)
    Select-It $row
    $row.SetFocus()
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    [System.Windows.Forms.SendKeys]::SendWait('e')
    Wait-Until { -not (Item-Like $window (Row-Pattern $subject)) } 'the conversation to leave the list on e' 30 | Out-Null
    Check $true 'the e key archives'
    [System.Windows.Forms.SendKeys]::SendWait('z')
    Wait-Until { Item-Like $window (Row-Pattern $subject) } 'the conversation to come back on z' 30 | Out-Null
    Check $true 'the z key undoes'

    # Delete goes to the Trash, where it is found again.
    $row = Item-Like $window (Row-Pattern $subject)
    Select-It $row
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Invoke-Id $window 'Delete'
    Wait-Until { -not (Item-Like $window (Row-Pattern $subject)) } 'the deleted conversation to leave the list' 30 | Out-Null
    Check $true 'delete takes the conversation out of the Inbox'
    $box = By-Id $window 'Mailbox'
    $box.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $trash = Wait-Until { $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty 'Trash'), (Condition $AE::ControlTypeProperty $ControlType::ListItem)))) } 'the Trash entry' 15
    Select-It $trash
    Wait-Until { Item-Like $window (Row-Pattern $subject) } 'the conversation in the Trash' 30 | Out-Null
    Check $true 'the deleted conversation is in the Trash'

    # A conversation with one reply in the Trash opens there as that reply, not as the rest of it.
    $partial = Wait-Until { Item-Like $window 'This is message 11 of the demo' } 'the reply that was deleted from its conversation' 30
    Select-It $partial
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    $header = Wait-Until { $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader')) } 'the message line' 30
    Check ($header.Current.Name -match 'message 11 of the demo') "the Trash shows the deleted reply ($($header.Current.Name))"
    Check (@($window.FindAll($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader'))).Count -eq 1) 'the Trash shows only the deleted message of the conversation'

    # Back in the Inbox, a conversation with a file offers it for saving.
    $box.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $inbox = Wait-Until { $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty 'Inbox'), (Condition $AE::ControlTypeProperty $ControlType::ListItem)))) } 'the Inbox entry' 15
    Select-It $inbox
    Wait-Until { (List-Items $window).Count -ge 5 } 'the Inbox again' 30 | Out-Null
    $found = $null
    foreach ($item in (List-Items $window)) {
        Select-It $item
        $found = $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::AutomationIdProperty 'AttachmentSave'), (Condition $AE::ControlTypeProperty $ControlType::Button))))
        $deadline = (Get-Date).AddSeconds(3)
        while (-not $found -and (Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 300
            $found = $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty 'AttachmentSave'))
        }
        if ($found) { break }
    }
    Check ($null -ne $found) 'a conversation with a file offers it for saving'
    Check ($found.Current.Name -match '^Save statement-\d+\.pdf$') "the file is offered by name ($($found.Current.Name))"
    # The same conversation has a photo whose content id the email never uses, which is a file to offer.
    # The file buttons sit next to each other, so the rest are read as the siblings of the first. A search
    # over the whole window can lose its way at the email's web view.
    function Offered {
        $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
        $names = @()
        for ($e = $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty 'AttachmentSave')); $e -and $e.Current.AutomationId -eq 'AttachmentSave'; $e = $walker.GetNextSibling($e)) { $names += $e.Current.Name }
        $names
    }
    # The window's list of children can lag behind the page, so a conversation that shows no files is opened
    # again before it counts as missing them.
    $rowName = $item.Current.Name
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        $deadline = (Get-Date).AddSeconds(6)
        while (@((Offered) -match '^Save photo\d+\.png$').Count -eq 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
        if (@((Offered) -match '^Save photo\d+\.png$').Count -gt 0) { break }
        Write-Host "attempt ${attempt}: no photo offered, opening the conversation again"
        $other = (List-Items $window) | Where-Object { $_.Current.Name -ne $rowName } | Select-Object -First 1
        Select-It $other
        Start-Sleep -Seconds 1
        Select-It (Wait-Until { Item-Like $window ([regex]::Escape($rowName)) } 'the conversation row' 15)
    }
    $offered = @(Offered)
    if (@($offered -match '^Save photo\d+\.png$').Count -eq 0) {
        # What is on screen instead, for the log.
        $buttons = @($window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Button)) | ForEach-Object { $_.Current.AutomationId + '=' + $_.Current.Name })
        Write-Host "app running: $(-not $process.HasExited); buttons: $($buttons -join ' | ')"
    }
    Check (@($offered -match '^Save photo\d+\.png$').Count -gt 0) "a photo with a content id the email does not use is offered ($($offered -join ', '))"
    Check (@($offered -match '^Save logo').Count -eq 0) 'a picture that belongs to the email is not offered as a file'

    # An email with a picture on the web shows the blocked count and fetches nothing.
    $blockedText = $null
    foreach ($item in (List-Items $window)) {
        Select-It $item
        $deadline = (Get-Date).AddSeconds(3)
        while (-not $blockedText -and (Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 300
            foreach ($text in $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))) {
                if ($text.Current.Name -match '^Images from the web are blocked \(\d+\)$') { $blockedText = $text.Current.Name }
            }
        }
        if ($blockedText) { break }
    }
    Check ($null -ne $blockedText) "an email with a picture on the web shows the blocked count ($blockedText)"
    Start-Sleep -Seconds 2
    $hits = 0
    while ($pictures.Pending()) { $pictures.AcceptTcpClient().Close(); $hits++ }
    Check ($hits -eq 0) 'no picture was requested from the web'

    # Allow images lets the email's picture host answer, once.
    $allow = Wait-Until { By-Id $window 'AllowImages' } 'the Allow images button' 30
    $allow.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    $png = [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==')
    $head = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Type: image/png`r`nContent-Length: $($png.Length)`r`nConnection: close`r`n`r`n")
    $deadline = (Get-Date).AddSeconds(20)
    $hits = 0
    # A hit is answered with a picture so that the web view does not try again.
    while (((Get-Date) -lt $deadline) -and ($hits -eq 0 -or (Get-Date) -lt $quiet)) {
        if ($pictures.Pending()) {
            $client = $pictures.AcceptTcpClient()
            $stream = $client.GetStream()
            $stream.Write($head, 0, $head.Length)
            $stream.Write($png, 0, $png.Length)
            $client.Close()
            $hits++
            $quiet = (Get-Date).AddSeconds(3)
        } else { Start-Sleep -Milliseconds 200 }
    }
    Check ($hits -eq 1) "after Allow images the picture was requested exactly once ($hits)"
    Write-Host 'all inbox checks passed'
} finally {
    $pictures.Stop()
    if (-not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
    cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
    Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
}
