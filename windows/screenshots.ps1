# Saves a picture of each page of the main window of the fixture build in the light and the dark
# theme, with the default accent and with plum, for a look at the theme in the CI run's artifacts.
# The default accent runs also take Organize on the demo mailbox after a look, after the labels and
# with proposals for new mail. The Inbox is also shot with the message that carries a stack of marks open. Each section of the Settings window is taken too, General also with plum.
# Run with Windows PowerShell 5.1.
#   powershell windows/screenshots.ps1 -Exe <path to the fixture LazyMail.exe> -Out <folder>
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out,
    [int] $Seconds = 60
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type -Namespace Win32 -Name Dpi -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Win32.Dpi]::SetProcessDPIAware()
Add-Type -Namespace Win32 -Name Move -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool MoveWindow(System.IntPtr hWnd, int x, int y, int w, int h, bool repaint);'
New-Item -ItemType Directory -Force $Out | Out-Null

$AE = [Windows.Automation.AutomationElement]
$Descendants = [Windows.Automation.TreeScope]::Descendants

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

function Text-Of($window, [string] $id) { (By-Id $window $id).Current.Name }

function Invoke-It($element) { $element.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }

function Press-Id($window, [string] $id) {
    $button = Wait-Until { By-Id $window $id } "the control $id"
    Wait-Until { if ($button.Current.IsEnabled) { $true } } "$id to be enabled" | Out-Null
    Invoke-It $button
}

function Find-Item($window, [string] $name) {
    $entry = Condition $AE::ControlTypeProperty ([Windows.Automation.ControlType]::RadioButton)
    $window.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty $name), $entry)))
}

function Shot($window, [string] $name) {
    Start-Sleep -Seconds 1
    $r = $window.Current.BoundingRectangle
    $bitmap = New-Object System.Drawing.Bitmap([int]$r.Width, [int]$r.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen([int]$r.X, [int]$r.Y, 0, 0, $bitmap.Size)
    $bitmap.Save((Join-Path $Out "$name.png"))
    $graphics.Dispose()
    $bitmap.Dispose()
}

# The newest demo message has a stack of 30 marks on a letter of its subject and sender; its row and the reading
# pane must keep the ink inside their own lines.
function Shoot-Marks($window, [string] $tag) {
    $entry = Condition $AE::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)
    $row = Wait-Until { $window.FindAll($Descendants, $entry) | Where-Object { $_.Current.Name -like '*stacked marks*' } | Select-Object -First 1 } 'the row with the stack of marks'
    $row.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until { By-Id $window 'ThreadView' } 'the conversation' | Out-Null
    # The email is drawn once its view has a height; before that the pane is empty.
    Wait-Until { $view = $window.FindFirst($Descendants, (Condition $AE::NameProperty 'Message')); if ($view -and $view.Current.BoundingRectangle.Height -gt 0) { $true } } 'the email to be drawn' | Out-Null
    Shot $window "Inbox-marks-$tag"
}

# The page is longer than the window; the end of it holds the moves and the proposals.
function Scroll-Down($window) {
    # The page is rebuilt while a step settles, so the scroller may take a moment to come back.
    $scroller = Wait-Until { $window.FindFirst($Descendants, (Condition $AE::IsScrollPatternAvailableProperty $true)) } 'the scrolling page' 15
    $scroller.GetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern).SetScrollPercent(-1, 100)
}

# Organize on the demo mailbox, in the order of windows/organize-ui.ps1.
function Shoot-Organize($window, $fixture, [string] $tag) {
    Press-Id $window 'OrganizeLook'
    Wait-Until { (Text-Of $window 'OrganizeLookResult') -match 'senders sorted' } 'the look to finish' | Out-Null
    Shot $window "Organize-look-$tag"

    Press-Id $window 'OrganizeLabel'
    Wait-Until { (Text-Of $window 'OrganizeLabelResult') -match '^Labelled \d+ messages' } 'the labels' | Out-Null
    Scroll-Down $window
    Shot $window "Organize-plan-$tag"

    Press-Id $window 'OrganizeSample'
    Press-Id $window 'OrganizeMove'
    # The dialog that asks before the mail moves.
    $button = Condition $AE::ControlTypeProperty ([Windows.Automation.ControlType]::Button)
    $ok = New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty 'Move'), $button)
    Invoke-It (Wait-Until { $window.FindFirst($Descendants, $ok) } 'the Move button of the dialog')
    Wait-Until { (Text-Of $window 'OrganizeMoveResult') -match '^Moved \d+' } 'the moves' | Out-Null

    Invoke-It (Wait-Until { By-Id $fixture 'FixtureSeedMore' } 'the seed button of the fixture tools')
    # The core runs one pass every 30 seconds, so the proposals may wait for the retry.
    $box = Condition $AE::ControlTypeProperty ([Windows.Automation.ControlType]::CheckBox)
    try {
        Wait-Until { $window.FindFirst($Descendants, $box) } 'proposals for the new mail' 150 | Out-Null
    } catch {
        Write-Host "no proposals for the picture: $_"
        return
    }
    Scroll-Down $window
    Shot $window "Organize-proposals-$tag"
}

# The Settings window opens where Windows puts it, which can be partly off a small screen; the picture is
# taken from its client area, so bring all of it onto the screen first.
function Fit-OnScreen($window) {
    $r = $window.Current.BoundingRectangle
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    $w = [Math]::Min([int]$r.Width, $screen.Width - 40)
    $h = [Math]::Min([int]$r.Height, $screen.Height - 40)
    [void][Win32.Move]::MoveWindow([IntPtr]$window.Current.NativeWindowHandle, $screen.X + 20, $screen.Y + 20, $w, $h, $true)
    Start-Sleep -Milliseconds 500
}

# The Settings window opens from the gear; each section is picked from its list and shot once it has loaded.
function Shoot-Settings($process, $window, [string] $tag, [string[]] $sections) {
    Press-Id $window 'SettingsButton'
    $settings = Wait-Until { Window-Named $process 'Settings' } 'the Settings window'
    Fit-OnScreen $settings
    $entry = Condition $AE::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)
    foreach ($name in $sections) {
        $item = Wait-Until { $settings.FindFirst($Descendants, (New-Object Windows.Automation.AndCondition((Condition $AE::NameProperty $name), $entry))) } "the $name section of Settings"
        $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
        $title = Wait-Until { $t = By-Id $settings 'SectionTitle'; if ($t -and $t.Current.Name -eq $name -and $t.Current.ItemStatus -eq 'loaded') { $t } } "the $name section to load"
        if ($name -eq 'Devices') { Wait-Until { By-Id $settings 'DevicesState' } 'the Devices state line' | Out-Null }
        Shot $settings "Settings-$name-$tag"
        # A section longer than the window is shot a page at a time.
        $pageScroller = $settings.FindAll($Descendants, (Condition $AE::IsScrollPatternAvailableProperty $true)) |
            Where-Object { $_.GetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern).Current.VerticallyScrollable } | Select-Object -First 1
        if ($pageScroller) {
            $scroll = $pageScroller.GetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern)
            $view = $scroll.Current.VerticalViewSize
            $step = $view / (100 - $view) * 100
            $at = 0
            $page = 1
            while ($at -lt 100 -and $page -lt 8) {
                $page++
                $at = [Math]::Min(100, $at + $step)
                $scroll.SetScrollPercent(-1, $at)
                Shot $settings "Settings-$name-$tag-$page"
            }
        }
    }
    $settings.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
}

$allSections = 'General', 'Accounts', 'Devices', 'AI', 'Organize', 'Mail', 'Notifications', 'Privacy', 'About'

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
    $env:ALAZY_FIXTURE_NOTICES = '1'
    $process = Start-Process $Exe -ArgumentList "--fixture", "local" -PassThru
    try {
        $window = Wait-Until { if ($process.HasExited) { throw "$Exe stopped with exit code $($process.ExitCode)" }; Window-Named $process 'Alazy' } 'the main window'
        $fixture = Wait-Until { Window-Named $process 'Fixture tools' } 'the fixture tools window'
        $fixture.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Minimized)
        foreach ($page in 'Today', 'Inbox', 'Organize') {
            $item = Wait-Until { Find-Item $window $page } "the $page entry of the left rail"
            $item.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
            Start-Sleep -Seconds 2
            Shot $window "$page-$theme$suffix"
            if ($page -eq 'Inbox') { Shoot-Marks $window "$theme$suffix" }
        }
        if (-not $accent) { Shoot-Organize $window $fixture $theme }
        Shoot-Settings $process $window "$theme$suffix" $(if ($accent) { @('General') } else { $allSections })
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        cmdkey /delete:"Alazy:$local\Alazy" | Out-Null
        Remove-Item $local -Recurse -Force -ErrorAction SilentlyContinue
    }
}
Remove-Item Env:\ALAZY_THEME, Env:\ALAZY_FIXTURE_NOTICES
