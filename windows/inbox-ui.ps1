# Drives the Inbox page of the fixture build through UI Automation: the list shows the generated
# conversations, selecting one shows it, a message that is read stops being unread, archive takes
# a conversation out of the Inbox and Undo brings it back, the same by keyboard, delete goes to
# the Trash, and an attachment is offered for saving. An email whose picture lives on the web
# is shown with its images hidden and its tracking pixel counted, and the server of that picture sees
# no request until Allow images is pressed, and then only the one picture of that email. The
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

# Serves one pixel over TLS and remembers which paths were asked for: a request is a picture the
# app fetched. Only the fixture app trusts its certificate.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Threading;

public sealed class PictureServer : IDisposable
{
    static readonly byte[] Pixel = Convert.FromBase64String("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==");
    readonly TcpListener listener = new TcpListener(IPAddress.Loopback, 0);
    readonly X509Certificate2 certificate;
    readonly List<string> paths = new List<string>();
    int connections;

    public PictureServer(X509Certificate2 certificate)
    {
        this.certificate = certificate;
        listener.Start();
        new Thread(Accept) { IsBackground = true }.Start();
    }

    public int Port { get { return ((IPEndPoint)listener.LocalEndpoint).Port; } }

    // Every accepted connection, used or not: opening one already tells the sender the address and the host name.
    public int Connections { get { return Thread.VolatileRead(ref connections); } }

    public string[] Paths()
    {
        lock (paths) return paths.ToArray();
    }

    void Accept()
    {
        while (true)
        {
            TcpClient client;
            try { client = listener.AcceptTcpClient(); }
            catch (Exception) { return; }
            Interlocked.Increment(ref connections);
            ThreadPool.QueueUserWorkItem(delegate { Answer(client); });
        }
    }

    void Answer(TcpClient client)
    {
        using (client)
        {
            try
            {
                using (var tls = new SslStream(client.GetStream(), false))
                {
                    tls.AuthenticateAsServer(certificate, false, SslProtocols.Tls12, false);
                    var head = new StringBuilder();
                    var one = new byte[1];
                    while (head.Length < 8192 && tls.Read(one, 0, 1) == 1)
                    {
                        head.Append((char)one[0]);
                        var n = head.Length;
                        if (n >= 4 && head[n - 4] == '\r' && head[n - 3] == '\n' && head[n - 2] == '\r' && head[n - 1] == '\n') break;
                    }
                    var line = head.ToString().Split(' ');
                    // A connection opened ahead of time and never used sends nothing.
                    if (line.Length < 2) return;
                    lock (paths) paths.Add(line[1]);
                    var reply = "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: " + Pixel.Length + "\r\nConnection: close\r\n\r\n";
                    var bytes = Encoding.ASCII.GetBytes(reply);
                    tls.Write(bytes, 0, bytes.Length);
                    tls.Write(Pixel, 0, Pixel.Length);
                    tls.Flush();
                }
            }
            catch (Exception) { }
        }
    }

    public void Dispose() { listener.Stop(); }
}
'@

# The demo mails point their remote pictures at images.example.test, which the fixture app maps to
# this PC. A key of the older kind, because SslStream cannot serve with a CNG one.
$certificate = New-SelfSignedCertificate -DnsName 'images.example.test' -CertStoreLocation Cert:\CurrentUser\My -KeyAlgorithm RSA -KeyLength 2048 -KeySpec KeyExchange -Provider 'Microsoft Enhanced RSA and AES Cryptographic Provider'
$pictures = New-Object PictureServer($certificate)

$local = Join-Path ([IO.Path]::GetTempPath()) ("alazy-inbox-" + [guid]::NewGuid())
New-Item -ItemType Directory $local | Out-Null
$env:LOCALAPPDATA = $local
$env:LAZYMAIL_DEMO_IMAGES = 'https://images.example.test:' + $pictures.Port
$env:ALAZY_FIXTURE_IMAGE_HOST = 'images.example.test'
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
    $box.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $inbox = Wait-Until { $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty 'Inbox'), (Condition $AE::ControlTypeProperty $ControlType::ListItem)))) } 'the Inbox entry' 15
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
    $tools = Wait-Until {
        $both = New-Object Windows.Automation.AndCondition((Condition $AE::ProcessIdProperty $process.Id), (Condition $AE::NameProperty 'Fixture tools'))
        $AE::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $both)
    } 'the fixture tools window' 30
    Invoke-Id $tools 'FixtureSeedMore'
    Wait-Until { Item-Like $window '\(2\), .*This is message 58 of the demo' } 'the row to count the reply' 30 | Out-Null
    Wait-Until { (& $headers) -eq 2 } 'the reply to appear in the open conversation' 30 | Out-Null
    Check ((& $headers) -eq 2) 'new mail in the open conversation shows in the reading pane'

    # An email with a picture on the web is shown with its images hidden, its tracking pixel counted
    # and nothing fetched.
    $hiddenText = $null
    foreach ($item in (List-Items $window)) {
        # A row the list has just replaced is gone from the tree; the next one is tried.
        try { Select-It $item } catch { continue }
        $deadline = (Get-Date).AddSeconds(3)
        while (-not $hiddenText -and (Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 300
            foreach ($text in $window.FindAll($Descendants, (Condition $AE::ControlTypeProperty $ControlType::Text))) {
                if ($text.Current.Name -eq 'Images are hidden to protect your privacy') { $hiddenText = $text.Current.Name }
            }
        }
        if ($hiddenText) { break }
    }
    Check ($null -ne $hiddenText) 'an email with a picture on the web says its images are hidden'
    $allow = Wait-Until { By-Id $window 'AllowImages' } 'the Allow images button' 30
    Check ($allow.Current.Name -eq 'Allow images') 'the notice has an Allow images button'
    $trackers = Wait-Until { By-Id $window 'TrackersRemoved' } 'the tracker count' 30
    Check ($trackers.Current.Name -match '^\d+ trackers? removed$') "the tracking pixel is counted ($($trackers.Current.Name))"
    Start-Sleep -Seconds 2
    Check ($pictures.Connections -eq 0 -and $pictures.Paths().Count -eq 0) "nothing connected to the picture host before Allow ($($pictures.Connections) connections, $($pictures.Paths() -join ', '))"

    # Allow images loads that email's picture and nothing else: not the tracking pixel, not another email's.
    $allow.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Until { $pictures.Paths().Count -ge 1 } 'the picture of the email to be requested' 30 | Out-Null
    Wait-Until { -not (By-Id $window 'AllowImages') } 'the Allow images button to go' 30 | Out-Null
    Start-Sleep -Seconds 3
    $asked = @($pictures.Paths())
    Check ($asked.Count -eq 1 -and $asked[0] -match '^/banner-\d+\.png$') "exactly the email's own picture was requested ($($asked -join ', '))"
    Check (-not ($asked -match '/open-')) 'the tracking pixel was not requested'
    Check ($null -ne (By-Id $window 'TrackersRemoved')) 'the tracker count stays after the images were allowed'
    Write-Host 'all inbox checks passed'
} finally {
    $pictures.Dispose()
    Remove-Item "Cert:\CurrentUser\My\$($certificate.Thumbprint)" -ErrorAction SilentlyContinue
    if (-not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(5000)) { $process.Kill(); $process.WaitForExit() }
    }
    cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
    Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
}
