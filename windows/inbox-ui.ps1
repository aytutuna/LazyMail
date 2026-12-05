# Drives the Inbox page of the fixture build through UI Automation: the list shows the generated
# conversations, selecting one shows it, a message that is read stops being unread, archive takes
# a conversation out of the Inbox and Undo brings it back, the same by keyboard, delete goes to
# the Trash, and an attachment is offered for saving. An email whose picture lives on the web
# shows how many were blocked, and the listener that serves that picture sees no request. The
# fixture build has a demo account with generated mail, so no mail server is needed.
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
Add-Type -Namespace Win32 -Name Dpi -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Win32.Dpi]::SetProcessDPIAware()
Add-Type -Namespace Win32 -Name Move -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool MoveWindow(System.IntPtr hWnd, int x, int y, int w, int h, bool repaint);'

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

# A line of the folders pane, found by the start of its name.
function Pane-Item($window, [string] $pattern) {
    $pane = By-Id $window 'FolderPane'
    if (-not $pane) { return }
    foreach ($item in $pane.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::ListItem))) {
        if ($item.Current.Name -match $pattern) { return $item }
    }
}

function Set-Text($element, [string] $text) { $element.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($text) }

function Tools-Window {
    Wait-Until {
        $both = New-Object Windows.Automation.AndCondition((Condition $AE::ProcessIdProperty $process.Id), (Condition $AE::NameProperty 'Fixture tools'))
        $AE::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
    } 'the fixture tools window' 30
}

# A command that does not fit the bar moves into its "..." menu; the menu is opened when the control is not in the bar.
function Find-Command($window, [string] $id) {
    $button = By-Id $window $id
    if ($button -and -not $button.Current.IsOffscreen) { return $button }
    $more = By-Id $window 'MoreButton'
    if ($more) {
        $more.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
        Start-Sleep -Milliseconds 300
    }
    By-Id $window $id
}

function Invoke-Id($window, [string] $id) {
    $button = Wait-Until { Find-Command $window $id } "the control $id" 30
    Wait-Until { if ($button.Current.IsEnabled) { $true } } "$id to be enabled" 30 | Out-Null
    $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# A row is found by its subject between the commas of its name, so that a reply to it is not taken for it.
function Row-Pattern([string] $subject) { ', ' + [regex]::Escape($subject) + ', ' }

function Subject-Of([string] $name) { ($name -replace '^Unread, ', '') -split ', ' | Select-Object -Index 1 }

# A dialog is found by its title; its buttons are read from the nearest ancestor of the title that holds them.
function Dialog-Button($window, [string] $title, [string] $name) {
    $text = $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty $title), (Condition $AE::ControlTypeProperty $ControlType::Text))))
    if (-not $text) { return }
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $both = New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty $name), (Condition $AE::ControlTypeProperty $ControlType::Button))
    for ($up = $walker.GetParent($text); $up -and $up -ne $window; $up = $walker.GetParent($up)) {
        $button = $up.FindFirst($Descendants, $both)
        if ($button) { return $button }
    }
}

function Press-Dialog($window, [string] $title, [string] $name) {
    $button = Wait-Until { Dialog-Button $window $title $name } "the $name button of the dialog $title" 30
    $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Until { -not (Dialog-Button $window $title $name) } "the dialog $title to close" 30 | Out-Null
}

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
$process = Start-Process $Exe -ArgumentList '--fixture', 'local', '--seed', '59' -PassThru
try {
    $window = Wait-Until {
        $both = New-Object Windows.Automation.AndCondition((Condition $AE::ProcessIdProperty $process.Id), (Condition $AE::NameProperty 'Alazy'))
        $AE::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
    } 'the main window' 60
    # At this width Mark read, Flag and Undo no longer fit the reading pane's bar and sit in its "..." menu.
    [void][Win32.Move]::MoveWindow([IntPtr]$window.Current.NativeWindowHandle, 20, 20, 1366, 700, $true)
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

    # Showing a conversation whose newest message is already read still marks the older unread one.
    $older = Wait-Until { Item-Like $window '^Unread, .*, Re: older mail still unread, ' } 'a conversation with an unread message under a read one' 30
    $olderName = $older.Current.Name -replace '^Unread, ', ''
    Select-It $older
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Wait-Until { Item-Like $window ('^' + [regex]::Escape($olderName)) } 'the older message to be marked read' 30 | Out-Null
    Check $true 'an older unread message is marked read although the newest one was not unread'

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

    # Flag says what it did, both ways.
    $row = Item-Like $window (Row-Pattern $subject)
    Select-It $row
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    # Some demo conversations start flagged, so the first answer is either one.
    # The status line sits behind the mail view in the automation tree, so the row's name tells.
    $was = (Item-Like $window (Row-Pattern $subject)).Current.Name -match ', Flagged$'
    Invoke-Id $window 'Flag'
    Wait-Until { if (((Item-Like $window (Row-Pattern $subject)).Current.Name -match ', Flagged$') -ne $was) { $true } } 'the row to change its flag' 30 | Out-Null
    Check $true "Flag turns the row's flag ($(if ($was) { 'off' } else { 'on' }))"
    Invoke-Id $window 'Flag'
    Wait-Until { if (((Item-Like $window (Row-Pattern $subject)).Current.Name -match ', Flagged$') -eq $was) { $true } } 'the flag to turn back' 30 | Out-Null
    Check $true 'Flag again turns it back'

    # The Move menu is filled when it opens, for the conversation that is open then.
    Invoke-Id $window 'Move'
    $target = Wait-Until { $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty 'Archive'), (Condition $AE::ControlTypeProperty $ControlType::MenuItem)))) } 'the Move menu to list a folder' 15
    Check ($null -ne $target) 'the Move menu lists the other folders'
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
    Wait-Until { -not $window.FindFirst($Descendants, (Condition $AE::ControlTypeProperty $ControlType::MenuItem)) } 'the Move menu to close' 15 | Out-Null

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
    $trash = Wait-Until { Pane-Item $window '^Trash' } 'the Trash entry of the folders pane' 15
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

    # Delete forever asks first: Cancel keeps the conversation, the confirmation removes it from the Trash.
    $doomed = Wait-Until { Item-Like $window (Row-Pattern $subject) } 'the deleted conversation in the Trash' 30
    Select-It $doomed
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Invoke-Id $window 'DeleteForever'
    Press-Dialog $window 'Delete for good?' 'Cancel'
    Start-Sleep -Seconds 1
    Check ($null -ne (Item-Like $window (Row-Pattern $subject))) 'cancelling Delete forever keeps the conversation'
    Invoke-Id $window 'DeleteForever'
    Press-Dialog $window 'Delete for good?' 'Delete forever'
    Wait-Until { -not (Item-Like $window (Row-Pattern $subject)) } 'the conversation to leave the Trash' 30 | Out-Null
    Check $true 'confirming Delete forever removes the conversation from the Trash'

    # Empty Trash names the demo account's Trash, and only the confirmation empties it.
    Invoke-Id $window 'EmptyTrash'
    $line = Wait-Until {
        foreach ($text in $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))) {
            if ($text.Current.Name -match 'me@demo\.test: Trash, \d+ messages') { return $text.Current.Name }
        }
    } 'the dialog naming the Trash of the demo account' 30
    Check $true "the Empty Trash dialog names the demo account's Trash"
    Press-Dialog $window 'Empty Trash?' 'Cancel'
    Start-Sleep -Seconds 1
    Check ((List-Items $window).Count -gt 0) 'cancelling Empty Trash keeps the Trash as it was'
    Invoke-Id $window 'EmptyTrash'
    Press-Dialog $window 'Empty Trash?' 'Empty Trash'
    Wait-Until { (List-Items $window).Count -eq 0 } 'the Trash to be empty' 30 | Out-Null
    Check $true 'confirming Empty Trash empties the Trash'

    # Back in the Inbox, a conversation with a file offers it for saving.
    $inbox = Wait-Until { Pane-Item $window '^Inbox' } 'the Inbox entry of the folders pane' 15
    Select-It $inbox
    Wait-Until { (List-Items $window).Count -ge 5 } 'the Inbox again' 30 | Out-Null
    # A conversation shows the person's own reply from Sent as well as what the Inbox holds.
    $withReply = Wait-Until { Item-Like $window 'This is message 19 of the demo' } 'the conversation with a reply in Sent' 30
    Select-It $withReply
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation view' 30 | Out-Null
    Wait-Until { @($window.FindAll($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader'))).Count -ge 1 } 'the message lines' 30 | Out-Null
    Check (@($window.FindAll($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader'))).Count -eq 2) 'the Inbox conversation shows its reply from Sent'
    $found = $null
    foreach ($item in (List-Items $window)) {
        # A row the list has just replaced is gone from the tree; the next one is tried.
        try { Select-It $item } catch { continue }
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
    # over the whole window can lose its way at the email's web view, so the app puts the files before it.
    function Offered {
        $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
        $names = @()
        for ($e = $window.FindFirst($Descendants, (Condition $AE::AutomationIdProperty 'AttachmentSave')); $e -and $e.Current.AutomationId -eq 'AttachmentSave'; $e = $walker.GetNextSibling($e)) { $names += $e.Current.Name }
        $names
    }
    Wait-Until { @((Offered) -match '^Save photo\d+\.png$').Count -gt 0 } 'the photo to be offered' 15 | Out-Null
    $offered = @(Offered)
    Check (@($offered -match '^Save photo\d+\.png$').Count -gt 0) "a photo with a content id the email does not use is offered ($($offered -join ', '))"
    Check (@($offered -match '^Save logo').Count -eq 0) 'a picture that belongs to the email is not offered as a file'

    # Mail that syncs into the open conversation shows in the reading pane. With 59 messages the
    # next one made is a reply to message 58, a conversation of one.
    $headers = { @($window.FindAll($Descendants, (Condition $AE::AutomationIdProperty 'MessageHeader'))).Count }
    $alone = Wait-Until { Item-Like $window 'This is message 58 of the demo' } 'a conversation of one message'
    Select-It $alone
    Wait-Until { (& $headers) -eq 1 } 'the one message line' 30 | Out-Null
    $tools = Tools-Window
    Invoke-Id $tools 'FixtureSeedMore'
    Wait-Until { Item-Like $window '\(2\), .*This is message 58 of the demo' } 'the row to count the reply' 30 | Out-Null
    Wait-Until { (& $headers) -eq 2 } 'the reply to appear in the open conversation' 30 | Out-Null
    Check ((& $headers) -eq 2) 'new mail in the open conversation shows in the reading pane'

    # An email with a picture on the web shows the blocked count and fetches nothing.
    $blockedText = $null
    foreach ($item in (List-Items $window)) {
        # A row the list has just replaced is gone from the tree; the next one is tried.
        try { Select-It $item } catch { continue }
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
    # The pane shows what is unread beside each mailbox.
    $counted = Wait-Until { Pane-Item $window '^Inbox, \d+ unread' } 'the Inbox line of the folders pane to carry its unread count' 30
    Check ($null -ne $counted) "the folders pane shows the unread count ($($counted.Current.Name))"

    # A folder is made, shows in the pane and opens, is renamed, and goes when deleted.
    Invoke-Id $window 'NewFolder'
    Wait-Until { By-Id $window 'FolderName' } 'the new folder box' 30 | Out-Null
    Set-Text (By-Id $window 'FolderName') 'Test box'
    Press-Dialog $window 'New folder' 'Create'
    $made = Wait-Until { Pane-Item $window '^Test box$' } 'the new folder in the pane' 30
    Check ($null -ne $made) 'a new folder shows in the folders pane'
    Wait-Until { $title = By-Id $window 'ListTitle'; if ($title -and $title.Current.Name -eq 'Test box') { $true } } 'the new folder to open' 30 | Out-Null
    Check $true 'the new folder opens, empty'
    Invoke-Id $window 'RenameFolder'
    Wait-Until { By-Id $window 'FolderName' } 'the rename box' 30 | Out-Null
    Set-Text (By-Id $window 'FolderName') 'Test box two'
    Press-Dialog $window 'Rename folder' 'Rename'
    Wait-Until { Pane-Item $window '^Test box two$' } 'the renamed folder in the pane' 30 | Out-Null
    Check ($null -eq (Pane-Item $window '^Test box$')) 'a renamed folder carries its new name'
    Select-It (Pane-Item $window '^Test box two$')
    Invoke-Id $window 'DeleteFolder'
    Wait-Until { -not (Pane-Item $window '^Test box two$') } 'the deleted folder to leave the pane' 30 | Out-Null
    Check $true 'a deleted folder leaves the folders pane'

    # Search finds a word of the seeded mail, and Escape goes back to the Inbox.
    $search = By-Id $window 'SearchBox'
    $search.SetFocus()
    Set-Text $search 'Corner'
    [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Wait-Until { (List-Items $window).Count -ge 1 -and (By-Id $window 'ListTitle').Current.Name -eq 'Search: Corner' } 'the search hits' 30 | Out-Null
    Check ($null -ne (Item-Like $window 'Corner Shop')) 'a search finds the seeded word'
    $search.SetFocus()
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
    Wait-Until { (By-Id $window 'ListTitle').Current.Name -eq 'Inbox' } 'the search to end on Escape' 30 | Out-Null
    Check $true 'Escape leaves the search for the Inbox'

    # An account that needs a sign-in gets a banner with a button, and it goes once mail syncs.
    $tools = Tools-Window
    Invoke-Id $tools 'FixtureNeedsSignIn'
    $banner = Wait-Until { By-Id $window 'SignInBanner' } 'the sign-in banner' 30
    Check ($banner.Current.Name -match 'me@demo\.test needs you to sign in') "the banner names the account ($($banner.Current.Name))"
    Check ($null -ne (By-Id $window 'SignInButton')) 'the banner has a sign-in button'
    Invoke-Id $tools 'FixtureSeedMore'
    Wait-Until { -not (By-Id $window 'SignInBanner') } 'the banner to go once mail syncs' 30 | Out-Null
    Check $true 'the banner goes when the account syncs again'

    # The first download shows each folder, the Inbox first, with its rate and the time left.
    Invoke-Id $tools 'FixtureDownload'
    $line = Wait-Until { By-Id $window 'DownloadFolder' } 'the download line' 30
    Check ($line.Current.Name -match '^Inbox: 1\D?200 of 4\D?000, 35 a second, about 2 minutes left$') "the download shows the Inbox first with rate and time left ($($line.Current.Name))"
    Invoke-Id $tools 'FixtureDownloaded'
    Wait-Until { -not (By-Id $window 'DownloadStatus') } 'the download status to go' 30 | Out-Null
    Check $true 'the download status goes when the folders are in'

    # More mail reaches the Trash while the question is open: nothing is deleted, and the question
    # comes again with the new count. This is last because the new mail moves the demo's numbering.
    Select-It (Wait-Until { Pane-Item $window '^Trash' } 'the Trash entry' 15)
    Wait-Until { (By-Id $window 'ListTitle').Current.Name -eq 'Trash' } 'the Trash to open' 30 | Out-Null
    Invoke-Id $window 'EmptyTrash'
    Wait-Until { Dialog-Button $window 'Empty Trash?' 'Empty Trash' } 'the first Empty Trash question' 30 | Out-Null
    Invoke-Id $tools 'FixtureGrowTrash'
    Wait-Until { $grown = By-Id $tools 'FixtureGrowTrash'; if ($grown -and $grown.Current.Name -eq 'Trash grown') { $true } } 'the new mail to reach the Trash' 30 | Out-Null
    (Dialog-Button $window 'Empty Trash?' 'Empty Trash').GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    try { Wait-Until {
        foreach ($text in $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))) {
            if ($text.Current.Name -match 'me@demo\.test: Trash, [1-9]\d* messages') { return $true }
        }
        $script:seen = @($window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text)) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'Trash|messages|Empty' }) -join ' | '
    } 'the Empty Trash question asked again with the new count' 30 | Out-Null } catch { throw "$_ (texts: $script:seen)" }
    Check $true 'a Trash that grew while the question was open is asked about again'
    Press-Dialog $window 'Empty Trash?' 'Cancel'
    Select-It (Wait-Until { Pane-Item $window '^Inbox' } 'the Inbox entry' 15)
    Wait-Until { (By-Id $window 'ListTitle').Current.Name -eq 'Inbox' } 'the Inbox to open' 30 | Out-Null
    Select-It (Wait-Until { Pane-Item $window '^Trash' } 'the Trash entry' 15)
    try { Wait-Until { (List-Items $window).Count -ge 2 } 'the new messages in the Trash' 30 | Out-Null } catch { throw "$_ (rows: $((List-Items $window).Count))" }
    Check $true 'nothing was emptied while the count was not agreed'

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
