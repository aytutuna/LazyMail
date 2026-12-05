using System.Globalization;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using uniffi.lazymail_core;
using Windows.ApplicationModel.DataTransfer;
using Windows.Graphics;
using Windows.System;

namespace LazyMail;

// A message being written, in a window of its own. Open it with a ComposeRequest: a blank message, an
// answer to an email, a forward or a saved draft.
sealed class ComposeWindow : Window
{
    // A draft saved by the last tick or a send, then the person goes on typing.
    static readonly TimeSpan AutosaveAfter = TimeSpan.FromSeconds(5);

    readonly CoreHost host;
    readonly ComposeRequest request;
    readonly MailWebView editor = new();
    readonly ComboBox from = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    readonly TextBox to = new();
    readonly TextBox cc = new();
    readonly TextBox bcc = new();
    readonly TextBox subject = new();
    readonly StackPanel ccRow;
    readonly StackPanel bccRow;
    readonly StackPanel files = new() { Orientation = Orientation.Horizontal, Spacing = 6 };
    readonly TextBlock status = new() { Style = Resource<Style>("AlazyCaption") };
    readonly ToggleButton plain = new() { Content = Strings.Get("ComposePlain") };
    readonly Button send = new() { Content = Strings.Get("ComposeSend"), Style = Resource<Style>("AlazyPrimaryButton") };
    readonly OneShotTimer autosave = new();
    readonly List<AttachedFile> attached = [];
    readonly Dictionary<string, TaskCompletionSource<EditorContent>> waiting = [];
    // Drafts saved for an account the message has since moved away from; removed once the new account has its own.
    readonly List<(string Account, string MessageId)> stale = [];

    AccountInfo[] accounts = [];
    string accountId;
    ComposeKind kind;
    string? inReplyTo;
    IReadOnlyList<string> references = [];
    string? draftId;
    string? draftMessageId;
    bool started;
    bool loading = true;
    bool saving;
    bool sending;
    bool done;
    bool pasteAsText;
    bool closing;
    // Set by the person's typing in the editor, which the text boxes and attachments can't show.
    bool edited;
    // The fields and attachments as Fill left them; a message the person has not changed is not saved.
    string baseline = "";
    int next;

    ComposeWindow(CoreHost host, LocalSettings settings, ComposeRequest request)
    {
        this.host = host;
        this.request = request;
        accountId = request.AccountId;
        kind = request.Kind;

        ccRow = Row("ComposeCc", cc);
        bccRow = Row("ComposeBcc", bcc);
        Title = Strings.Get("ComposeTitleNew");
        AppWindow.Resize(new SizeInt32(900, 760));
        Content = Layout();
        Appearance.Register(this, settings);
        AppWindow.Closing += OnClosing;
        Closed += (_, _) =>
        {
            autosave.Stop();
            host.Event -= OnEvent;
        };
        Activated += async (_, _) =>
        {
            if (started) return;
            started = true;
            try
            {
                await Start();
            }
            catch (Exception e)
            {
                status.Text = Failed(e);
            }
        };
    }

    public static void Open(CoreHost host, LocalSettings settings, ComposeRequest request) =>
        new ComposeWindow(host, settings, request).Activate();

    static string Failed(Exception e) => Strings.Get("ActionFailed") + " " + e.Message;

    static T Resource<T>(string key) => (T)Application.Current.Resources[key];

    static void Name(DependencyObject element, string idAndName, string? name = null)
    {
        AutomationProperties.SetAutomationId(element, idAndName);
        AutomationProperties.SetName(element, name ?? Strings.Get(idAndName));
    }

    StackPanel Row(string key, TextBox box)
    {
        Name(box, key);
        box.PlaceholderText = Strings.Get(key);
        box.TextChanged += (_, _) => Changed();
        return new StackPanel { Spacing = 2, Children = { Label(key), box }, Visibility = Visibility.Collapsed };
    }

    static TextBlock Label(string key) => new() { Text = Strings.Get(key), Style = Resource<Style>("AlazyCaption") };

    UIElement Layout()
    {
        Name(from, "ComposeFrom");
        from.SelectionChanged += (_, _) => AccountPicked();
        Name(to, "ComposeTo");
        to.TextChanged += (_, _) => Changed();
        Name(subject, "ComposeSubject");
        subject.TextChanged += (_, _) =>
        {
            Title = subject.Text.Length > 0 ? subject.Text : Strings.Get("ComposeTitleNew");
            Changed();
        };
        Name(send, "ComposeSend");
        send.Click += async (_, _) => await Send();
        Name(plain, "ComposePlain");
        plain.Click += async (_, _) =>
        {
            edited = true;
            await SwitchFormat(plain.IsChecked == true ? EditorFormat.Plain : EditorFormat.Rich);
        };
        var discard = new Button { Content = Strings.Get("ComposeDiscard"), Style = Resource<Style>("AlazyQuietButton") };
        Name(discard, "ComposeDiscard");
        discard.Click += async (_, _) => await Discard();
        var attach = new Button { Content = Strings.Get("ComposeAttach"), Style = Resource<Style>("AlazyQuietButton") };
        Name(attach, "ComposeAttach");
        attach.Click += async (_, _) => await PickFiles();
        var showCc = new HyperlinkButton { Content = Strings.Get("ComposeCc"), Padding = new Thickness(6, 0, 6, 0) };
        showCc.Click += (_, _) => ccRow.Visibility = Visibility.Visible;
        Name(showCc, "ComposeShowCc");
        var showBcc = new HyperlinkButton { Content = Strings.Get("ComposeBcc"), Padding = new Thickness(6, 0, 6, 0) };
        showBcc.Click += (_, _) => bccRow.Visibility = Visibility.Visible;
        Name(showBcc, "ComposeShowBcc");
        Name(files, "ComposeAttachments");
        AutomationProperties.SetAutomationId(status, "ComposeStatus");

        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { send, attach, plain, discard } };
        var toRow = new Grid { ColumnSpacing = 4 };
        toRow.ColumnDefinitions.Add(new ColumnDefinition());
        toRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        toRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        var toColumn = new StackPanel { Spacing = 2, Children = { Label("ComposeTo"), to } };
        toRow.Children.Add(toColumn);
        Grid.SetColumn(showCc, 1);
        Grid.SetColumn(showBcc, 2);
        showCc.VerticalAlignment = showBcc.VerticalAlignment = VerticalAlignment.Bottom;
        toRow.Children.Add(showCc);
        toRow.Children.Add(showBcc);

        var top = new StackPanel
        {
            Spacing = 8,
            Padding = new Thickness(16, 12, 16, 8),
            Children =
            {
                bar,
                new StackPanel { Spacing = 2, Children = { Label("ComposeFrom"), from } },
                toRow,
                ccRow,
                bccRow,
                new StackPanel { Spacing = 2, Children = { Label("ComposeSubject"), subject } },
                new ScrollViewer { HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, Content = files },
            },
        };
        var root = new Grid { AllowDrop = true };
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition());
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.Children.Add(top);
        // Added before the editor: UI Automation (and so a screen reader) does not reach what follows the web view.
        status.Margin = new Thickness(16, 6, 16, 8);
        Grid.SetRow(status, 2);
        root.Children.Add(status);
        var editorHost = new Border { Style = Resource<Style>("AlazySurface"), Margin = new Thickness(16, 0, 16, 0), Child = editor };
        Grid.SetRow(editorHost, 1);
        root.Children.Add(editorHost);
        root.DragOver += (_, e) =>
        {
            if (e.DataView.Contains(StandardDataFormats.StorageItems)) e.AcceptedOperation = DataPackageOperation.Copy;
        };
        root.Drop += async (_, e) => await AddDropped(e.DataView);
        root.KeyboardAccelerators.Add(Accelerator(VirtualKey.Enter, async () => await Send()));
        root.KeyboardAccelerators.Add(Accelerator(VirtualKey.S, async () => await SaveDraft()));
#if FIXTURE
        FixtureTools(top);
#endif
        return new Border { Style = Resource<Style>("AlazySurface"), Child = root };
    }

    static KeyboardAccelerator Accelerator(VirtualKey key, Func<Task> run)
    {
        var accelerator = new KeyboardAccelerator { Key = key, Modifiers = VirtualKeyModifiers.Control };
        accelerator.Invoked += async (_, e) =>
        {
            e.Handled = true;
            await run();
        };
        return accelerator;
    }

    string ContentMessage(EditorFormat format, string html, string text, QuoteSource? quote = null, bool flowed = false) =>
        ComposeBridge.SetContent(format, html, text, quote, flowed, pasteAsText);

    // The Mail setting that pastes everything as plain text; unreadable settings leave the default.
    async Task<bool> ReadPasteAsText()
    {
        try
        {
            return SettingValue.Bool((await host.SyncedValues())?.GetValueOrDefault(SyncedKeys.PastePlain), false);
        }
        catch (Exception)
        {
            return false;
        }
    }

    async Task Start()
    {
        host.Event += OnEvent;
        accounts = await host.Read(core => core.Accounts());
        foreach (var a in accounts) from.Items.Add(new ComboBoxItem { Content = a.Address, Tag = a.Id });
        from.SelectedIndex = Math.Max(0, Array.FindIndex(accounts, a => a.Id == accountId));
        if (accounts.Length > 0) accountId = accounts[from.SelectedIndex].Id;
        from.Visibility = accounts.Length > 1 ? Visibility.Visible : Visibility.Collapsed;

        var loaded = new TaskCompletionSource();
        editor.PageLoaded += () => loaded.TrySetResult();
        editor.MessageReceived += OnEditorMessage;
        editor.FilesDropped += async paths => await AddFiles(paths);
        await editor.Start(Path.Combine(AppContext.BaseDirectory, "web"));
        editor.Show("editor.html");
        await loaded.Task;
        MatchEditorTheme();
        ((FrameworkElement)Content).ActualThemeChanged += (_, _) => MatchEditorTheme();
        pasteAsText = await ReadPasteAsText();
        try
        {
            await Fill();
        }
        catch (CoreException e)
        {
            status.Text = e.Message;
        }
        baseline = State();
        loading = false;
        if (to.Text.Length == 0) to.Focus(FocusState.Programmatic);
        else editor.Post(ComposeBridge.Focus());
        if (request.Kind != ComposeKind.Draft) await ApplyDefaultFormat();
    }

    // The Mail setting for the format of new messages, the account's own first; the window works the same when it cannot be read.
    async Task ApplyDefaultFormat()
    {
        try
        {
            if (MailPrefs.WriteFormat(await host.SyncedValues(), Own) != "plain") return;
            plain.IsChecked = true;
            await SwitchFormat(EditorFormat.Plain);
        }
        catch (Exception)
        {
            plain.IsChecked = false;
        }
    }

    void MatchEditorTheme()
    {
        if (editor.Core is { } web)
            web.Profile.PreferredColorScheme = ((FrameworkElement)Content).ActualTheme == ElementTheme.Dark
                ? Microsoft.Web.WebView2.Core.CoreWebView2PreferredColorScheme.Dark
                : Microsoft.Web.WebView2.Core.CoreWebView2PreferredColorScheme.Light;
    }

    string Own => accounts.FirstOrDefault(a => a.Id == accountId)?.Address ?? "";

    async Task Fill()
    {
        switch (request.Kind)
        {
            case ComposeKind.New:
                FillLink(request.Link);
                break;
            case ComposeKind.Draft:
                await FillDraft(request.Draft!);
                break;
            default:
                await FillAnswer();
                break;
        }
    }

    void FillLink(MailtoLink? link)
    {
        if (link is not null)
        {
            to.Text = link.To;
            cc.Text = link.Cc;
            bcc.Text = link.Bcc;
            if (cc.Text.Length > 0) ccRow.Visibility = Visibility.Visible;
            if (bcc.Text.Length > 0) bccRow.Visibility = Visibility.Visible;
            subject.Text = link.Subject;
        }
        editor.Post(ContentMessage(EditorFormat.Rich, link is { Body.Length: > 0 } ? TextToHtml(link.Body) : "", ""));
    }

    async Task FillAnswer()
    {
        var id = request.MessageId;
        var detail = await host.Read(core => core.Message(accountId, id));
        var html = await host.Read(core => core.QuoteHtml(accountId, id)) ?? TextToHtml(detail.BodyText ?? "");
        var plan = ComposeReply.Plan(kind, detail, Own);
        to.Text = MailAddresses.Format(plan.To);
        cc.Text = MailAddresses.Format(plan.Cc);
        if (cc.Text.Length > 0) ccRow.Visibility = Visibility.Visible;
        subject.Text = plan.Subject;
        if (kind != ComposeKind.Forward)
        {
            inReplyTo = plan.InReplyTo;
            references = plan.References;
        }
        var quote = new QuoteSource(
            kind switch { ComposeKind.Forward => "forward", ComposeKind.ReplyAll => "reply-all", _ => "reply" },
            MailAddresses.Format(new MailAddress(string.IsNullOrWhiteSpace(detail.Summary.FromName) ? null : detail.Summary.FromName, detail.Summary.FromAddr)),
            MailAddresses.Parse(detail.To).Addresses.Select(MailAddresses.Format).ToList(),
            MailAddresses.Parse(detail.Cc).Addresses.Select(MailAddresses.Format).ToList(),
            DateTimeOffset.FromUnixTimeSeconds(detail.Summary.Date).ToLocalTime().ToString("ddd, d MMM yyyy HH:mm", CultureInfo.CurrentCulture),
            detail.Summary.Subject,
            html);
        editor.Post(ContentMessage(EditorFormat.Rich, "", "", quote));
        if (kind == ComposeKind.Forward) await Keep(detail);
    }

    async Task FillDraft(DraftInfo draft)
    {
        var detail = await host.Read(core => core.Message(accountId, draft.Summary.Id));
        to.Text = draft.To;
        cc.Text = draft.Cc;
        bcc.Text = draft.Bcc;
        if (cc.Text.Length > 0) ccRow.Visibility = Visibility.Visible;
        if (bcc.Text.Length > 0) bccRow.Visibility = Visibility.Visible;
        subject.Text = detail.Summary.Subject;
        inReplyTo = draft.InReplyTo;
        references = detail.References;
        draftId = draft.DraftId;
        draftMessageId = draft.MessageId;
        // So that a reopened reply-all still gets the outside-address check on sending.
        kind = ComposeReply.DraftKind(draft.InReplyTo, MailAddresses.Parse(draft.To).Addresses.Concat(MailAddresses.Parse(draft.Cc).Addresses).Count());
        if (detail.BodyHtml is { Length: > 0 } html)
        {
            editor.Post(ContentMessage(EditorFormat.Rich, LazymailCoreMethods.CleanHtml(html).Html, ""));
        }
        else
        {
            plain.IsChecked = true;
            // The saved text part is format=flowed; the page reads it back as written.
            editor.Post(ContentMessage(EditorFormat.Plain, "", detail.BodyText ?? "", flowed: true));
        }
        await Keep(detail);
    }

    // A forward and a reopened draft carry the original's files along.
    async Task Keep(MessageDetail detail)
    {
        var wanted = detail.Attachments.Where(a => a.Filename.Length > 0).ToList();
        if (wanted.Count == 0) return;
        status.Text = Strings.Get("ComposeFetching");
        var missing = new List<string>();
        foreach (var a in wanted)
        {
            try
            {
                var data = await host.Read(core => core.Attachment(accountId, detail.Summary.Id, a.Id));
                Attach(new AttachedFile(a.Filename, a.Mime.Length > 0 ? a.Mime : "application/octet-stream", data));
            }
            catch (CoreException)
            {
                missing.Add(a.Filename);
            }
        }
        status.Text = missing.Count > 0 ? string.Format(Strings.Get("ComposeAttachFailed"), string.Join(", ", missing)) : "";
    }

    static string TextToHtml(string text) =>
        System.Net.WebUtility.HtmlEncode(text).Replace("\r\n", "\n").Replace("\n", "<br>");

    string State() => string.Join(
        "\u0001",
        accountId,
        to.Text,
        cc.Text,
        bcc.Text,
        subject.Text,
        string.Join("\u0002", attached.Select(a => $"{a.Name}:{a.Data.Length}")));

    bool Dirty => edited || State() != baseline;

    // A change the person made starts the countdown to the next saved draft again. The text boxes
    // also report what Fill put in them, late, so a message that is as it was filled stays unsaved.
    void Changed()
    {
        if (loading || done || !Dirty) return;
        autosave.Start(AutosaveAfter, async () => await SaveDraft());
    }

    void Edited()
    {
        edited = true;
        Changed();
    }

    void AccountPicked()
    {
        if (loading || from.SelectedItem is not ComboBoxItem { Tag: string id } || id == accountId) return;
        // The draft stays where it was saved until the new account has saved one of its own.
        if (draftMessageId is { } old) stale.Add((accountId, old));
        draftId = draftMessageId = null;
        accountId = id;
        Changed();
    }

    async Task SwitchFormat(EditorFormat target)
    {
        EditorContent current;
        try
        {
            current = await ReadEditor();
        }
        catch (TimeoutException)
        {
            plain.IsChecked = target != EditorFormat.Plain;
            return;
        }
        // The words go over; formatting does not survive a switch to plain text.
        editor.Post(target == EditorFormat.Plain
            ? ContentMessage(target, "", current.Text)
            : ContentMessage(target, current.Html, current.Text));
        Changed();
    }

    async void OnEvent(CoreEvent e)
    {
        if (e is CoreEvent.NeedsSignIn n && n.AccountId == accountId) status.Text = n.Reason;
        if (e is CoreEvent.SettingsChanged)
        {
            pasteAsText = await ReadPasteAsText();
            editor.Post(ComposeBridge.PasteAsText(pasteAsText));
        }
    }

    // The editor page's messages: changes, the content that was asked for, and pastes that need the host.
    async void OnEditorMessage(string json)
    {
        try
        {
            await HandleEditorMessage(json);
        }
        catch (Exception e)
        {
            status.Text = Failed(e);
        }
    }

    async Task HandleEditorMessage(string json)
    {
        switch (ComposeBridge.Parse(json))
        {
            case EditorEvent.Changed:
                Edited();
                break;
            case EditorEvent.Content c:
                if (waiting.Remove(c.Value.Id, out var wanted)) wanted.TrySetResult(c.Value);
                break;
            case EditorEvent.PasteHtml p:
                // The same cleaner as for a received email, except that style blocks and classes go.
                var cleaned = await host.Read(core => LazymailCoreMethods.CleanHtml(p.Html));
                editor.Post(ComposeBridge.InsertHtml(cleaned.Html));
                break;
            case EditorEvent.PasteImage:
                await PasteImage();
                break;
            case EditorEvent.Shortcut { Name: "send" }:
                await Send();
                break;
            case EditorEvent.Shortcut:
                await SaveDraft();
                break;
        }
    }

    Task<EditorContent> ReadEditor()
    {
        var id = $"c{++next}";
        var source = new TaskCompletionSource<EditorContent>();
        waiting[id] = source;
        editor.Post(ComposeBridge.GetContent(id));
        return Answer(id, source);
    }

    // The page answers at once; one that does not is stuck or gone, and waiting would freeze the window.
    async Task<EditorContent> Answer(string id, TaskCompletionSource<EditorContent> source)
    {
        try
        {
            return await source.Task.WaitAsync(TimeSpan.FromSeconds(15));
        }
        catch (TimeoutException)
        {
            waiting.Remove(id);
            status.Text = Strings.Get("ComposeEditorSilent");
            throw;
        }
    }

    ComposeFields Fields(MailAddresses.Parsed toList, MailAddresses.Parsed ccList, MailAddresses.Parsed bccList) =>
        new(null, toList.Addresses, ccList.Addresses, bccList.Addresses, subject.Text, inReplyTo, references);

    // False when the draft could not be saved; true when it was, or there was nothing to save.
    async Task<bool> SaveDraft()
    {
        autosave.Stop();
        if (done || loading || sending) return true;
        // A save that is already running finishes first, and this one then saves what came after it.
        while (saving) await Task.Delay(50);
        if (done || sending || !Dirty) return true;
        saving = true;
        var state = State();
        edited = false;
        try
        {
            var body = await ReadEditor();
            var typed = body.Typed.Trim().Length > 0;
            var empty = !typed && attached.Count == 0 && to.Text.Length == 0 && cc.Text.Length == 0 && bcc.Text.Length == 0 && subject.Text.Length == 0;
            if (empty && draftMessageId is null)
            {
                baseline = state;
                await RemoveStale();
                return true;
            }
            var message = ComposeOutgoing.Build(
                Fields(MailAddresses.Parse(to.Text), MailAddresses.Parse(cc.Text), MailAddresses.Parse(bcc.Text)),
                body,
                attached);
            var account = accountId;
            var (id, replaces) = (draftId, draftMessageId);
#if FIXTURE
            if (failSaves) throw new CoreException.Invalid("the fixture refuses draft saves");
#endif
            var saved = await host.Write(account, core => core.DraftSave(account, id, replaces, message));
            if (account == accountId) (draftId, draftMessageId) = (saved.DraftId, saved.MessageId);
            else stale.Add((account, saved.MessageId));
            baseline = state;
            await RemoveStale();
            status.Text = string.Format(Strings.Get("ComposeSaved"), DateTime.Now.ToString("t", CultureInfo.CurrentCulture));
            return true;
        }
        catch (CoreException e)
        {
            status.Text = string.Format(Strings.Get("ComposeSaveFailed"), e.Message);
        }
        catch (TimeoutException)
        {
        }
        catch (Exception e)
        {
            // A fault in the core's own code, not an answer from it; the person still hears that nothing was saved.
            status.Text = string.Format(Strings.Get("ComposeSaveFailed"), e.GetType().Name + ": " + e.Message);
        }
        finally
        {
            saving = false;
        }
        edited = true;
        return false;
    }

    async Task RemoveSavedDraft()
    {
        if (draftMessageId is { } id) stale.Add((accountId, id));
        draftId = draftMessageId = null;
        await RemoveStale();
    }

    async Task RemoveStale()
    {
        foreach (var draft in stale.ToList())
        {
            try
            {
                await host.Write(draft.Account, core => core.DraftRemove(draft.Account, draft.MessageId));
                stale.Remove(draft);
            }
            catch (CoreException)
            {
                // It stays in Drafts, and the person can remove it there.
            }
        }
    }

    async Task Send()
    {
        if (done || loading || sending) return;
        autosave.Stop();
        var toList = MailAddresses.Parse(to.Text);
        var ccList = MailAddresses.Parse(cc.Text);
        var bccList = MailAddresses.Parse(bcc.Text);
        var bad = toList.Invalid.Concat(ccList.Invalid).Concat(bccList.Invalid).FirstOrDefault();
        if (bad is not null)
        {
            status.Text = string.Format(Strings.Get("ComposeBadAddress"), bad);
            return;
        }
        var recipients = toList.Addresses.Concat(ccList.Addresses).Concat(bccList.Addresses).ToList();
        if (recipients.Count == 0)
        {
            status.Text = Strings.Get("ComposeNoRecipient");
            to.Focus(FocusState.Programmatic);
            return;
        }
        send.IsEnabled = false;
        sending = true;
        // A save that is already running finishes first, so it cannot leave a draft behind.
        while (saving) await Task.Delay(50);
        try
        {
            var body = await ReadEditor();
            var message = ComposeOutgoing.Build(Fields(toList, ccList, bccList), body, attached);
            var warnings = ComposeChecks.Check(
                kind,
                Own,
                recipients.Select(r => r.Email),
                body.Typed,
                attached.Count,
                attached.Sum(a => (long)a.Data.Length),
                System.Text.Encoding.UTF8.GetByteCount(body.Html) + System.Text.Encoding.UTF8.GetByteCount(body.Text),
                attached.Count > 0 ? await SizeLimit() : null);
            if (warnings.Count > 0 && !await Confirm(warnings)) return;
            var account = accountId;
            await host.Write(account, core => core.Send(account, message));
            done = true;
            await RemoveSavedDraft();
            Close();
        }
        catch (CoreException e)
        {
            status.Text = string.Format(Strings.Get("ComposeSendFailed"), e.Message);
        }
        catch (TimeoutException)
        {
        }
        catch (Exception e)
        {
            status.Text = string.Format(Strings.Get("ComposeSendFailed"), e.GetType().Name + ": " + e.Message);
        }
        finally
        {
            sending = false;
            send.IsEnabled = true;
        }
    }

    // None when the server names no limit or cannot be asked.
    async Task<ulong?> SizeLimit()
    {
        var account = accountId;
        try
        {
            return await host.Read(core => core.SmtpSizeLimit(account));
        }
        catch (CoreException)
        {
            return null;
        }
    }

    async Task<bool> Confirm(IReadOnlyList<SendWarning> warnings)
    {
        var lines = warnings.Select(w => w.Kind switch
        {
            SendWarningKind.OutsideAddresses => string.Format(Strings.Get("ComposeWarnOutside"), w.Detail),
            SendWarningKind.MissingAttachment => Strings.Get("ComposeWarnAttachment"),
            _ => string.Format(Strings.Get("ComposeWarnSize"), w.Detail, w.Limit),
        });
        var dialog = new ContentDialog
        {
            XamlRoot = Content.XamlRoot,
            Title = Strings.Get("ComposeWarnTitle"),
            Content = new TextBlock { Text = string.Join("\n\n", lines), TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = Strings.Get("ComposeSendAnyway"),
            CloseButtonText = Strings.Get("ComposeGoBack"),
            DefaultButton = ContentDialogButton.Close,
        };
        AutomationProperties.SetAutomationId(dialog, "ComposeWarning");
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    async Task Discard()
    {
        autosave.Stop();
        var worth = attached.Count > 0 || to.Text.Length > 0 || subject.Text.Length > 0;
        try
        {
            worth |= (await ReadEditor()).Typed.Trim().Length > 0;
        }
        catch (TimeoutException)
        {
            worth = true;
        }
        if (worth)
        {
            var dialog = new ContentDialog
            {
                XamlRoot = Content.XamlRoot,
                Title = Strings.Get("ComposeDiscardTitle"),
                Content = new TextBlock { Text = Strings.Get("ComposeDiscardBody"), TextWrapping = TextWrapping.Wrap },
                PrimaryButtonText = Strings.Get("ComposeDiscard"),
                CloseButtonText = Strings.Get("Cancel"),
                DefaultButton = ContentDialogButton.Close,
            };
            if (await dialog.ShowAsync() != ContentDialogResult.Primary)
            {
                Changed();
                return;
            }
        }
        done = true;
        // A save that is already running finishes first, so the draft removed is the one it stored.
        while (saving) await Task.Delay(50);
        await RemoveSavedDraft();
        Close();
    }

    // Closing keeps what was written as a draft. The close is held back while it is saved, and
    // when it can't be saved the person chooses, so nothing typed is lost without being asked.
    async void OnClosing(Microsoft.UI.Windowing.AppWindow sender, Microsoft.UI.Windowing.AppWindowClosingEventArgs e)
    {
        if (done || !started || loading) return;
        e.Cancel = true;
        // A send in progress closes the window itself when it succeeds, and keeps it when it does not.
        if (closing || sending) return;
        closing = true;
        try
        {
            if (!await SaveBeforeClosing()) return;
            done = true;
            Close();
        }
        catch (Exception ex)
        {
            status.Text = Failed(ex);
        }
        finally
        {
            closing = false;
        }
    }

    async Task<bool> SaveBeforeClosing()
    {
        while (true)
        {
            var saved = await SaveDraft();
            if (sending) return false;
            if (saved) return true;
            var dialog = new ContentDialog
            {
                XamlRoot = Content.XamlRoot,
                Title = Strings.Get("ComposeCloseTitle"),
                Content = new TextBlock { Text = Strings.Get("ComposeCloseBody"), TextWrapping = TextWrapping.Wrap },
                PrimaryButtonText = Strings.Get("ComposeSaveAgain"),
                SecondaryButtonText = Strings.Get("ComposeCloseAnyway"),
                CloseButtonText = Strings.Get("Cancel"),
                DefaultButton = ContentDialogButton.Primary,
            };
            AutomationProperties.SetAutomationId(dialog, "ComposeCloseDialog");
            switch (await dialog.ShowAsync())
            {
                case ContentDialogResult.Primary:
                    continue;
                case ContentDialogResult.Secondary:
                    return true;
                default:
                    return false;
            }
        }
    }

    async Task PickFiles()
    {
        var picker = new Microsoft.Windows.Storage.Pickers.FileOpenPicker(AppWindow.Id);
        picker.FileTypeFilter.Add("*");
        try
        {
            var picked = await picker.PickMultipleFilesAsync();
            await AddFiles(picked.Select(p => p.Path));
        }
        catch (Exception e)
        {
            status.Text = Failed(e);
        }
    }

    async Task AddDropped(DataPackageView view)
    {
        if (!view.Contains(StandardDataFormats.StorageItems)) return;
        try
        {
            var items = await view.GetStorageItemsAsync();
            await AddFiles(items.OfType<Windows.Storage.StorageFile>().Select(f => f.Path));
        }
        catch (Exception e)
        {
            status.Text = Failed(e);
        }
    }

    async Task AddFiles(IEnumerable<string> paths)
    {
        foreach (var path in paths.Where(p => p.Length > 0))
        {
            try
            {
                var data = await File.ReadAllBytesAsync(path);
                var type = (await Windows.Storage.StorageFile.GetFileFromPathAsync(path)).ContentType;
                Attach(new AttachedFile(Path.GetFileName(path), type.Length > 0 ? type : "application/octet-stream", data));
            }
            catch (Exception)
            {
                // The path can come from a drop or a picker and be anything: unreadable, gone, or not a file.
                status.Text = string.Format(Strings.Get("ComposeAttachFailed"), Path.GetFileName(path));
            }
        }
    }

    // A picture copied to the clipboard, such as a screenshot, becomes an attachment.
    async Task PasteImage()
    {
        try
        {
            var view = Clipboard.GetContent();
            if (!view.Contains(StandardDataFormats.Bitmap)) return;
            var reference = await view.GetBitmapAsync();
            using var stream = await reference.OpenReadAsync();
            using var memory = new MemoryStream();
            await stream.AsStreamForRead().CopyToAsync(memory);
            var type = stream.ContentType.Length > 0 ? stream.ContentType : "image/png";
            var extension = type == "image/png" ? "png" : type == "image/jpeg" ? "jpg" : "bmp";
            Attach(new AttachedFile($"image-{DateTime.Now:yyyyMMdd-HHmmss}.{extension}", type, memory.ToArray()));
        }
        catch (Exception e)
        {
            // Another program can hold the clipboard.
            status.Text = Failed(e);
        }
    }

    void Attach(AttachedFile file)
    {
        attached.Add(file);
        var remove = new Button
        {
            Content = new FontIcon { Glyph = "", FontSize = 10 },
            Padding = new Thickness(4),
            BorderThickness = new Thickness(0),
        };
        AutomationProperties.SetName(remove, string.Format(Strings.Get("ComposeRemoveAttachment"), file.Name));
        var chip = new Border
        {
            Style = Resource<Style>("AlazyCard"),
            Padding = new Thickness(8, 2, 2, 2),
            Child = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Spacing = 6,
                Children = { new TextBlock { Text = $"{file.Name} ({Size(file.Data.Length)})", VerticalAlignment = VerticalAlignment.Center }, remove },
            },
        };
        AutomationProperties.SetName(chip, file.Name);
        remove.Click += (_, _) =>
        {
            attached.Remove(file);
            files.Children.Remove(chip);
            Changed();
        };
        files.Children.Add(chip);
        Changed();
    }

    static string Size(long bytes) => bytes switch
    {
        < 1024 => $"{bytes} B",
        < 1024 * 1024 => $"{bytes / 1024.0:0.#} KB",
        _ => $"{bytes / (1024.0 * 1024.0):0.#} MB",
    };

#if FIXTURE
    bool failSaves;

    // For the UI test: pastes HTML through the page's own paste handler, and shows the document the
    // editor holds, which UI Automation cannot read from inside the web page.
    void FixtureTools(StackPanel into)
    {
        var shown = new TextBox { IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MaxHeight = 120 };
        Name(shown, "FixtureEditorHtml", "Editor document");
        var read = new Button { Content = "Read the editor" };
        Name(read, "FixtureReadEditor", "Read the editor");
        read.Click += async (_, _) => shown.Text = (await ReadEditor()).Html;
        var paste = new Button { Content = "Paste hostile HTML" };
        Name(paste, "FixturePasteHtml", "Paste hostile HTML");
        paste.Click += async (_, _) => await editor.Core!.ExecuteScriptAsync(
            """
            (() => {
              const data = new DataTransfer();
              data.setData("text/plain", "plain words");
              data.setData("text/html", '<p>visible words</p><script>alert(1)</script><style>p { color: red }</style><img src="https://tracker.example/p.gif"><a href="https://example.com/">a link</a>');
              const body = document.getElementById("body");
              body.focus();
              body.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
            })()
            """);
        var fail = new Button { Content = "Refuse draft saves" };
        Name(fail, "FixtureFailSaves", "Refuse draft saves");
        fail.Click += (_, _) => failSaves = true;
        // The synced settings are not ready in a fixture run, so this stands in for the switch in Settings > Mail.
        var plainPaste = new Button { Content = "Paste as plain text" };
        Name(plainPaste, "FixturePastePlain", "Paste as plain text");
        plainPaste.Click += (_, _) =>
        {
            pasteAsText = true;
            editor.Post(ComposeBridge.PasteAsText(true));
        };
        into.Children.Add(new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, Children = { paste, read, shown, fail, plainPaste } });
    }
#endif
}
