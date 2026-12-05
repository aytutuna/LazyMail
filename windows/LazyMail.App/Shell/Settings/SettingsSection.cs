using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using uniffi.lazymail_core;

namespace LazyMail;

sealed record SettingsContext(CoreHost Host, LocalSettings Local, Window Window, Action OpenOrganize);

readonly record struct Choice(string Value, string Label)
{
    public override string ToString() => Label;
}

// One page of the Settings window. The controls are built in code from the strings in Resources.resw,
// and rebuilt whenever what they show has changed.
abstract class SettingsSection : UserControl
{
    readonly StackPanel body = new() { Spacing = 12 };
    readonly IdleGate gate;
    readonly ActionGuard guard;
    readonly InfoBar error = new() { Severity = InfoBarSeverity.Error, IsOpen = false };
    readonly TextBlock title;
    bool building;
    bool again;
    bool fillFailed;

    protected SettingsSection(SettingsContext ctx, string titleKey)
    {
        Ctx = ctx;
        gate = new(DialogsClosed);
        guard = new(gate, ClearError, ShowError);
        title = new TextBlock { Text = Strings.Get(titleKey), Style = Styled("AlazyTitle") };
        AutomationProperties.SetAutomationId(title, "SectionTitle");
        AutomationProperties.SetName(title, Strings.Get(titleKey));
        AutomationProperties.SetAutomationId(error, "SettingsError");
        Content = new Border
        {
            Style = Styled("AlazySurface"),
            Child = new ScrollViewer { Content = new StackPanel { Spacing = 8, Padding = new Thickness(24), Children = { title, error, body } } },
        };
        body.Margin = new Thickness(0, 8, 0, 0);
        Loaded += async (_, _) =>
        {
            Ctx.Host.Event += OnEvent;
            await Rebuild();
            await Opened();
            // The smoke test waits for this before it looks for an error.
            AutomationProperties.SetItemStatus(title, "loaded");
        };
        Unloaded += (_, _) => Detach();
    }

    // The window calls this when it closes, in case WinUI does not raise Unloaded then.
    public void Detach() => Ctx.Host.Event -= OnEvent;

    protected SettingsContext Ctx { get; }

    // WinUI shows one dialog at a time, so a section that wants to open another waits for this one.
    protected bool DialogOpen => gate.DialogOpen;
    protected CoreHost Host => Ctx.Host;
    protected XamlRoot Root => XamlRoot;

    // Fills `into` with the controls for the current state of the core.
    protected abstract Task Fill(StackPanel into);

    // Runs once the page is first drawn, for what an event could not do while the page was away.
    protected virtual Task Opened() => Task.CompletedTask;

    // An event the section wants to redraw for; most do not.
    protected virtual bool Wants(CoreEvent e) => false;

    async void OnEvent(CoreEvent e) => await Handle(e);

    protected virtual Task Handle(CoreEvent e) => Wants(e) ? Rebuild() : Task.CompletedTask;

    // A request that arrives while a rebuild runs is not lost: the rebuild runs once more when it ends.
    protected async Task Rebuild()
    {
        if (building)
        {
            again = true;
            return;
        }
        building = true;
        try
        {
            do
            {
                again = false;
                try
                {
                    var typed = Typed(body);
                    var next = new StackPanel { Spacing = 12 };
                    await Fill(next);
                    Restore(next, typed);
                    body.Children.Clear();
                    body.Children.Add(next);
                    if (fillFailed) ClearError();
                    fillFailed = false;
                }
                catch (Exception e)
                {
                    fillFailed = true;
                    ShowError(e);
                }
            } while (again);
        }
        finally
        {
            building = false;
        }
    }

    static IEnumerable<UIElement> Controls(UIElement root)
    {
        yield return root;
        if (root is not Panel panel) yield break;
        foreach (var child in panel.Children)
            foreach (var inner in Controls(child)) yield return inner;
    }

    // What the person has typed, by the control's automation id or else its name, so a redraw does not
    // wipe a half-typed code. Boxes that share a name need an id of their own.
    static string Key(UIElement control)
    {
        var id = AutomationProperties.GetAutomationId(control);
        return id.Length > 0 ? id : AutomationProperties.GetName(control);
    }

    static Dictionary<string, string> Typed(UIElement root)
    {
        var typed = new Dictionary<string, string>();
        foreach (var control in Controls(root))
        {
            var name = Key(control);
            if (name.Length == 0) continue;
            if (control is TextBox { Text.Length: > 0 } box) typed[name] = box.Text;
            else if (control is PasswordBox { Password.Length: > 0 } password) typed[name] = password.Password;
        }
        return typed;
    }

    static void Restore(UIElement root, Dictionary<string, string> typed)
    {
        foreach (var control in Controls(root))
        {
            if (!typed.TryGetValue(Key(control), out var text)) continue;
            if (control is TextBox box) box.Text = text;
            else if (control is PasswordBox password) password.Password = text;
        }
    }

    protected void ShowError(Exception e)
    {
        error.Message = Say(e);
        error.IsOpen = true;
    }

    protected void ClearError() => error.IsOpen = false;

    // The sentence the core gives for a failed call.
    public static string Say(Exception e) => e switch
    {
        CoreException.NotFound x => x.detail,
        CoreException.Invalid x => x.detail,
        CoreException.SignIn x => x.detail,
        CoreException.Network x => x.detail,
        CoreException.Storage x => x.detail,
        CoreException.Sync x => x.detail,
        CoreException.Unsupported x => x.detail,
        CoreException.Busy x => x.detail,
        CoreException.Ai x => x.detail,
        _ => e.Message,
    };

    static Style Styled(string key) => (Style)Application.Current.Resources[key];

    protected static TextBlock Heading(string key)
    {
        var text = new TextBlock
        {
            Text = Strings.Get(key),
            Style = Styled("AlazyHeading"),
            Margin = new Thickness(0, 16, 0, 0),
        };
        AutomationProperties.SetHeadingLevel(text, AutomationHeadingLevel.Level2);
        return text;
    }

    protected static TextBlock Note(string text) => new() { Text = text, Style = Styled("AlazyBodySecondary") };

    // The detail line under a card's title.
    protected static TextBlock Caption(string text) => new() { Text = text, Style = Styled("AlazyCaption"), TextWrapping = TextWrapping.Wrap };

    // A group of things that belong together: an account, an engine, a model, a device.
    protected static UIElement Card(string title, params UIElement[] rows)
    {
        var inside = new StackPanel { Spacing = 6 };
        inside.Children.Add(new TextBlock { Text = title, Style = Styled("AlazyHeading"), TextWrapping = TextWrapping.Wrap });
        foreach (var row in rows) inside.Children.Add(row);
        return new Border { Style = Styled("AlazyCard"), Padding = (Thickness)Application.Current.Resources["AlazyCardPadding"], Child = inside };
    }

    // The text of a problem the person should read before going on, on the notice colors.
    protected static UIElement Notice(string text)
    {
        // The glyph is there so the warning does not rest on its color alone.
        var glyph = new FontIcon { Glyph = "", Style = Styled("AlazyNoticeGlyph") };
        AutomationProperties.SetAccessibilityView(glyph, Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
        var line = new TextBlock { Text = text, Style = Styled("AlazyNoticeLine") };
        Grid.SetColumn(line, 1);
        var grid = new Grid { ColumnSpacing = 8, ColumnDefinitions = { new ColumnDefinition { Width = GridLength.Auto }, new ColumnDefinition() }, Children = { glyph, line } };
        return new Border { Style = Styled("AlazyNotice"), Child = grid };
    }

    // The system's text colors for problems; they keep 4.5:1 on the light and dark backgrounds.
    protected static Brush CriticalBrush => (Brush)Application.Current.Resources["SystemFillColorCriticalBrush"];

    protected static TextBlock Line(string text) => new() { Text = text, Style = Styled("AlazyBody"), IsTextSelectionEnabled = true };

    protected ToggleSwitch Toggle(string key, bool on, Func<bool, Task> changed, bool enabled = true)
    {
        var toggle = new ToggleSwitch { Header = Strings.Get(key), IsOn = on, IsEnabled = enabled };
        AutomationProperties.SetName(toggle, Strings.Get(key));
        toggle.Toggled += async (_, _) => await Guard(() => changed(toggle.IsOn));
        return toggle;
    }

    protected ComboBox Pick(string key, IReadOnlyList<Choice> choices, string selected, Func<string, Task> changed, bool enabled = true)
    {
        var box = new ComboBox { Header = Strings.Get(key), ItemsSource = choices.ToList(), IsEnabled = enabled, MinWidth = 240 };
        AutomationProperties.SetName(box, Strings.Get(key));
        box.SelectedItem = choices.Cast<Choice?>().FirstOrDefault(c => c!.Value.Value == selected) ?? choices[0];
        // WinUI raises SelectionChanged again once the box is on screen, with the value it already had.
        var current = (box.SelectedItem as Choice?)?.Value;
        box.SelectionChanged += async (_, _) =>
        {
            if (box.SelectedItem is not Choice c || c.Value == current) return;
            current = c.Value;
            await Guard(() => changed(c.Value));
        };
        return box;
    }

    // The one button of a group that the person most likely wants is primary; the others are quiet.
    protected Button Act(string key, Func<Task> click, bool enabled = true, string? name = null, bool primary = false)
    {
        var button = new Button { Content = name ?? Strings.Get(key), IsEnabled = enabled, Style = Styled(primary ? "AlazyPrimaryButton" : "AlazyQuietButton") };
        AutomationProperties.SetName(button, name ?? Strings.Get(key));
        button.Click += async (_, _) => await Guard(click);
        return button;
    }

    protected static StackPanel Row(params UIElement[] items)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var item in items) row.Children.Add(item);
        return row;
    }

    // Runs one action of the person's; a refused call shows its sentence at the top.
    protected Task Guard(Func<Task> action, bool keepError = false) => guard.Run(action, keepError);

    // The settings folder and the AI settings each take their writes one at a time, in the order asked.
    const string SettingsQueue = CoreHost.SettingsQueue;
    internal const string AiQueue = "ai";

    protected Task Save(Action<Core> call) => Host.Write(SettingsQueue, call);

    protected Task<T> Save<T>(Func<Core, T> call) => Host.Write(SettingsQueue, call);

    // A setting by key: kept in the settings folder when it is one that syncs, on this PC otherwise.
    protected Task Put(string key, string value)
    {
        if (SyncedKeys.IsSynced(key)) return Save(c => c.SetSetting(key, value));
        Ctx.Local.Set(key, value);
        return Task.CompletedTask;
    }

    protected Task SaveAi(Action<Core> call) => Host.Write(AiQueue, call);

    // A link inside a dialog opens from the dialog itself: WinUI shows one dialog at a time, so the
    // address is written out here instead of asked about in a second one.
    protected static UIElement InlineLink(Uri uri)
    {
        var link = new HyperlinkButton { Content = uri.IdnHost, Padding = new Thickness(0) };
        AutomationProperties.SetName(link, uri.IdnHost);
        link.Click += async (_, _) =>
        {
            if (uri.Scheme == Uri.UriSchemeHttps) await Windows.System.Launcher.LaunchUriAsync(uri);
        };
        return new StackPanel { Children = { link, new TextBlock { Text = uri.AbsoluteUri, IsTextSelectionEnabled = true, TextWrapping = TextWrapping.Wrap } } };
    }

    protected Task Tell(string titleKey, string text) => Dialog(Strings.Get(titleKey), Line(text), null, "Close");

    protected async Task<bool> Ask(string titleKey, string text, string yesKey)
    {
        var content = Line(text);
        return await Dialog(Strings.Get(titleKey), content, yesKey, "Cancel");
    }

    // With `code`, the primary button stays off until four digits are typed in it.
    protected async Task<bool> Dialog(string title, UIElement content, string? primaryKey, string closeKey, TextBox? code = null)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = Root,
            RequestedTheme = Appearance.ThemeOf(Root),
            Title = title,
            Content = new ScrollViewer { Content = content, MaxHeight = 420 },
            CloseButtonText = Strings.Get(closeKey),
            DefaultButton = ContentDialogButton.Close,
        };
        if (primaryKey is not null) dialog.PrimaryButtonText = Strings.Get(primaryKey);
        if (code is not null)
        {
            dialog.IsPrimaryButtonEnabled = false;
            code.TextChanged += (_, _) => dialog.IsPrimaryButtonEnabled = code.Text.Trim().Length == 4 && code.Text.Trim().All(char.IsAsciiDigit);
        }
        return await Show(dialog) == ContentDialogResult.Primary;
    }

    protected async Task<ContentDialogResult> Show(ContentDialog dialog)
    {
        gate.DialogOpened();
        try
        {
            return await dialog.ShowAsync();
        }
        finally
        {
            gate.DialogClosed();
        }
    }

    // What a section skipped while a dialog was open can run now.
    protected virtual void DialogsClosed()
    {
    }

    // A new device asks the others to let it in, then types the code the other one shows.
    protected async Task<UIElement> JoinThisDevice(Func<Task>? joined = null)
    {
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(Heading("DevicesJoin"));
        panel.Children.Add(Row(
            Act("DevicesAskJoin", async () =>
            {
                await Save(c => c.RequestJoin());
                await Rebuild();
            }, primary: true),
            Act("DevicesCheckAnswers", async () =>
            {
                await Save(c => c.PullSettings());
                await Rebuild();
            })));
        JoinOffer[] offers;
        try
        {
            offers = await Host.Read(c => c.JoinOffers());
        }
        catch (CoreException)
        {
            // Offline, say: the buttons above still work and the rest of the page shows.
            panel.Children.Add(Note(Strings.Get("DevicesOffersFailed")));
            return panel;
        }
        foreach (var offer in offers)
        {
            var typed = new TextBox { Header = string.Format(Strings.Get("DevicesTypeCode"), offer.Name), MinWidth = 160 };
            AutomationProperties.SetName(typed, string.Format(Strings.Get("DevicesTypeCode"), offer.Name));
            AutomationProperties.SetAutomationId(typed, "DevicesCode-" + offer.DeviceId);
            panel.Children.Add(Line(string.Format(Strings.Get("DevicesShowCode"), offer.Name, offer.Code)));
            panel.Children.Add(typed);
            panel.Children.Add(Act("DevicesJoinFinish", async () =>
            {
                await Save(c => c.FinishJoin(offer.DeviceId, typed.Text.Trim()));
                if (joined is not null) await joined();
                await Rebuild();
            }));
        }
        return panel;
    }

    protected UIElement Recover(Func<Task>? recovered = null)
    {
        var code = new TextBox { Header = Strings.Get("DevicesRecoveryCode"), MinWidth = 320 };
        AutomationProperties.SetName(code, Strings.Get("DevicesRecoveryCode"));
        return new StackPanel
        {
            Spacing = 8,
            Children =
            {
                Heading("DevicesRecover"),
                code,
                Act("DevicesRecoverButton", async () =>
                {
                    var typed = code.Text.Trim();
                    await Save(c => c.Recover(typed));
                    if (recovered is not null) await recovered();
                    await Rebuild();
                }),
            },
        };
    }

    // What starting the settings sync came to: the recovery code once, to be kept.
    protected async Task Report(SettingsSetup? setup, string? movedTo = null)
    {
        switch (setup)
        {
            case SettingsSetup.Created created:
                await ShowRecoveryCode(created.RecoveryCode);
                break;
            case SettingsSetup.MustJoin:
                // Moving to a mailbox that holds settings changes nothing; the text says so and does not point at
                // Devices, which still shows the old folder.
                await Tell("SettingsTitle", movedTo is null
                    ? Strings.Get("SettingsMustJoin")
                    : string.Format(Strings.Get("SettingsMakeSyncMustJoin"), movedTo));
                break;
            case SettingsSetup.Failed failed:
                await Tell("SettingsTitle", string.Format(Strings.Get("SettingsSetupFailed"), failed.Detail));
                break;
        }
    }

    protected async Task ShowRecoveryCode(string code) =>
        await Dialog(Strings.Get("RecoveryCodeTitle"), RecoveryCodePanel(code), null, "Close");

    // The code with its copy button; `more` sit beside the button.
    protected StackPanel RecoveryCodePanel(string code, params UIElement[] more)
    {
        var copy = new Button { Content = Strings.Get("RecoveryCopy") };
        AutomationProperties.SetName(copy, Strings.Get("RecoveryCopy"));
        copy.Click += (_, _) =>
        {
            var data = new Windows.ApplicationModel.DataTransfer.DataPackage();
            data.SetText(code);
            Windows.ApplicationModel.DataTransfer.Clipboard.SetContentWithOptions(data,
                new Windows.ApplicationModel.DataTransfer.ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false });
        };
        var codeText = new TextBlock { Text = code, IsTextSelectionEnabled = true, FontFamily = new FontFamily("Consolas"), TextWrapping = TextWrapping.Wrap };
        AutomationProperties.SetName(codeText, Strings.Get("RecoveryCodeName"));
        return new StackPanel
        {
            Spacing = 12,
            Children = { Line(Strings.Get("RecoveryCodeBody")), codeText, Row([copy, .. more]) },
        };
    }

    protected Task<Dictionary<string, string>?> SyncedValues() => Host.SyncedValues();
}
