using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using uniffi.lazymail_core;
using Windows.System;
using Microsoft.UI.Text;

namespace LazyMail;

public sealed partial class InboxPage : Page
{
    // How far from the end of the list the next page is asked for.
    const int LoadAhead = 12;
    const int PageSize = 50;

    static readonly (string Role, string Name)[] Mailboxes =
    [
        ("inbox", "MailboxInbox"),
        ("sent", "MailboxSent"),
        ("drafts", "MailboxDrafts"),
        ("archive", "MailboxArchive"),
        ("trash", "MailboxTrash"),
        ("junk", "MailboxJunk"),
    ];

    readonly Shortcuts shortcuts = new();
    readonly OneShotTimer refresh = new();
    readonly OneShotTimer statusClear = new();
    CoreHost host = null!;
    LocalSettings settings = null!;
    MainWindow window = null!;
    InboxSource source = null!;
    MailActions actions = null!;
    Pager<MailRow> pager = null!;
    ThreadView thread = null!;
    string role = "inbox";
    MailRow? open;
    bool quiet;
    // The conversations setting is being written here; its change event is our own.
    bool writing;
    bool ready;
    bool navigated;
    // Actions that are still running, and whether the core changed under them meanwhile. A list
    // read while a row is on its way out would bring the row back.
    int acting;
    int actsBegun;
    bool stale;

    public InboxPage()
    {
        InitializeComponent();
        KeyDown += OnKey;
        CharacterReceived += OnCharacter;
        foreach (var (boxRole, name) in Mailboxes) Mailbox.Items.Add(new ComboBoxItem { Content = Strings.Get(name), Tag = boxRole });
        Mailbox.SelectedIndex = 0;
        ReadButton.Label = Strings.Get("ReadButtonUnread");
        UpdateTitle();
    }

    internal static Visibility IsUnread(int unread) => unread > 0 ? Visibility.Visible : Visibility.Collapsed;

    internal static Visibility IsFlagged(bool flagged) => flagged ? Visibility.Visible : Visibility.Collapsed;

    internal static Visibility IsMany(int count) => count > 1 ? Visibility.Visible : Visibility.Collapsed;

    internal static Windows.UI.Text.FontWeight Weight(int unread) => unread > 0 ? FontWeights.SemiBold : FontWeights.Normal;

    internal static string TimeOf(DateTimeOffset date) =>
        MailRow.TimeText(date, DateTimeOffset.Now, Strings.Get("ListYesterday"), CultureInfo.CurrentCulture);

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        var args = (PageArgs)e.Parameter;
        host = args.Host;
        settings = args.Settings;
        window = args.Window;
        navigated = true;
        source = new InboxSource(host);
        actions = args.Window.Actions;
        thread = new ThreadView(host, args.Window);
        thread.LinkRequested += OnLink;
        thread.Seen += OnSeen;
        thread.Status += s => Say(s);
        thread.Visibility = Visibility.Collapsed;
        MailHost.Children.Add(thread);
        pager = new Pager<MailRow>(PageSize, source.Fetch, r => r.Key);
        source.Loaded = () => pager.Items;
        List.ItemsSource = pager.Items;
        try
        {
            source.Single = !MailPrefs.Conversations(await host.SyncedValues());
        }
        catch (Exception)
        {
            Say(Strings.Get("ListFailed"));
        }
        if (!navigated) return;
        ConversationsToggle.IsChecked = !source.Single;
        host.Event += OnCore;
        ready = true;
        await Reload();
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        navigated = false;
        ready = false;
        host.Event -= OnCore;
        refresh.Stop();
        statusClear.Stop();
        if (thread is null) return;
        thread.Clear();
        MailHost.Children.Remove(thread);
    }

    async Task Reload()
    {
        quiet = true;
        try
        {
            await pager.Reset();
        }
        catch (Exception)
        {
            Say(Strings.Get("ListFailed"));
        }
        finally
        {
            quiet = false;
        }
        AfterLoad();
        await UpdateCount();
        if (stale && acting == 0)
        {
            stale = false;
            await Refresh();
        }
    }

    void AfterLoad()
    {
        EmptyList.Visibility = pager.Items.Count == 0 && !pager.HasMore ? Visibility.Visible : Visibility.Collapsed;
        if (pager.Items.Count == 0) ShowNone();
    }

    void ShowNone()
    {
        open = null;
        thread.Clear();
        thread.Visibility = Visibility.Collapsed;
        NoMessage.Visibility = Visibility.Visible;
        UpdateButtons();
    }

    async Task UpdateCount()
    {
        var wanted = role;
        try
        {
            var unread = await host.Read(c => c.Accounts().Sum(a => c.RoleView(a.Id, wanted) is { } view ? c.ViewUnread(a.Id, view) : 0u));
            if (wanted == role) UnreadCount.Text = unread > 0 ? string.Format(Strings.Get("ListUnread"), unread) : "";
        }
        catch (Exception)
        {
            // The count is a nicety; the list says when it cannot be read.
        }
    }

    void UpdateTitle() => ListTitle.Text = Strings.Get(Mailboxes.First(m => m.Role == role).Name);

    void OnCore(CoreEvent e)
    {
        if (e is CoreEvent.FolderSynced) refresh.Start(TimeSpan.FromMilliseconds(400), async () => await Refresh());
        if (e is CoreEvent.SettingsChanged) _ = FollowSettings();
    }

    // Settings > Mail may have switched conversations on or off, here or on another device.
    async Task FollowSettings()
    {
        var conversations = MailPrefs.Conversations(await host.SyncedValues());
        if (!ready || writing || conversations == !source.Single) return;
        source.Single = !conversations;
        ConversationsToggle.IsChecked = conversations;
        ShowNone();
        await Reload();
    }

    async Task Refresh()
    {
        if (!ready) return;
        Pager<MailRow>.Top? top;
        while (true)
        {
            if (acting > 0)
            {
                stale = true;
                return;
            }
            var before = actsBegun;
            try
            {
                top = await pager.FetchTop();
            }
            catch (Exception)
            {
                // The next change brings another try.
                return;
            }
            // Rows can be clicked while the core answers; only the list change itself is quiet.
            if (!ready) return;
            // An action that began, even one that has finished since, may have taken a row the read still holds.
            if (actsBegun == before) break;
        }
        MailRow? news = null;
        var listed = pager.Items.ToList();
        quiet = true;
        try
        {
            // A page that was loading at the time is not lost: Load refreshes once it is in.
            var refreshed = top is not null && pager.Apply(top);
            if (!refreshed) stale = true;
            // The row is a new object when its counts changed; the open one follows it. When a
            // sync or a rule took it out of the list, the pane stops showing it.
            if (open?.Key is { } key)
            {
                if (pager.Items.FirstOrDefault(r => r.Key == key) is { } row)
                {
                    // New mail in the open conversation shows in the pane too.
                    news = row.MessageId != open.MessageId || row.Count != open.Count ? row : null;
                    List.SelectedItem = row;
                    open = row;
                    UpdateButtons();
                }
                else if (refreshed)
                {
                    ShowNone();
                }
            }
        }
        finally
        {
            quiet = false;
        }
        AfterLoad();
        if (news is not null) await thread.Open(news, role);
        // A sync that changed nothing in the list leaves the count as it was.
        if (news is not null || !listed.SequenceEqual(pager.Items)) await UpdateCount();
    }

    void OnContainer(ListViewBase sender, ContainerContentChangingEventArgs args)
    {
        if (args.ItemIndex >= pager.Items.Count - LoadAhead && pager.HasMore) _ = Load();
    }

    async Task Load()
    {
        // The core still holds the rows being acted on, so the next page would start too early.
        if (acting > 0)
        {
            stale = true;
            return;
        }
        try
        {
            await pager.LoadMore();
        }
        catch (Exception)
        {
            Say(Strings.Get("ListFailed"));
        }
        AfterLoad();
        if (stale && acting == 0)
        {
            stale = false;
            await Refresh();
        }
    }

    async void OnSelected(object sender, SelectionChangedEventArgs e)
    {
        if (quiet || List.SelectedItem is not MailRow row) return;
        await Show(row);
    }

    async Task Show(MailRow row)
    {
        open = row;
        NoMessage.Visibility = Visibility.Collapsed;
        thread.Visibility = Visibility.Visible;
        UpdateButtons();
        await thread.Open(row, role);
    }

    // Messages read in the thread count as read in the list.
    async void OnSeen(MailRow row, string seenRole, IReadOnlyList<MessageSummary> messages)
    {
        try
        {
            await actions.SetSeen(row, seenRole, messages);
            await Refresh();
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    async void OnLink(LinkDecision link)
    {
        if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(XamlRoot, link.Uri!);
        else if (link.Kind == LinkKind.Compose && open is { } row)
            ComposeWindow.Open(host, settings, ComposeRequest.FromLink(row.AccountId, MailtoLink.Parse(link.Uri!)));
    }

    void OnMailbox(object sender, SelectionChangedEventArgs e)
    {
        if (!ready || Mailbox.SelectedItem is not ComboBoxItem { Tag: string chosen } || chosen == role) return;
        SetRole(chosen);
    }

    async void SetRole(string next)
    {
        role = next;
        source.Role = next;
        var at = Array.FindIndex(Mailboxes, m => m.Role == next);
        if (Mailbox.SelectedIndex != at) Mailbox.SelectedIndex = at;
        UpdateTitle();
        EmptyTrashButton.Visibility = next == "trash" ? Visibility.Visible : Visibility.Collapsed;
        ShowNone();
        await Reload();
    }

    async void OnConversations(object sender, RoutedEventArgs e)
    {
        source.Single = ConversationsToggle.IsChecked != true;
        var value = SettingValue.Text(!source.Single);
        // Without a sync account the choice holds for this run only.
        writing = true;
        try
        {
            if (await host.SyncedValues() is not null) await host.Write(CoreHost.SettingsQueue, c => c.SetSetting(SyncedKeys.Conversations, value));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
        finally
        {
            writing = false;
        }
        ShowNone();
        await Reload();
    }

    // What the buttons offer follows the open row: the read button says what it would do.
    void UpdateButtons()
    {
        var has = open is not null;
        foreach (var b in new AppBarButton[] { ArchiveButton, DeleteButton, MoveButton, ReadButton, FlagButton, PopOutButton, DeleteForeverButton })
            b.IsEnabled = has;
        ArchiveButton.IsEnabled = has && role == "inbox";
        foreach (var b in new AppBarButton[] { ReplyButton, ReplyAllButton, ForwardButton }) b.IsEnabled = has && role != "drafts";
        ReadButton.Label = Strings.Get(open?.Unread > 0 ? "ReadButtonRead" : "ReadButtonUnread");
    }

    // The folders are read when the menu opens, for the row that is open then.
    async void OnMoveOpening(object? sender, object e)
    {
        MoveMenu.Items.Clear();
        if (open is not { } row) return;
        var from = role;
        try
        {
            var targets = await source.MoveTargets(row.AccountId, from);
            if (open != row) return;
            foreach (var (name, folderId) in targets)
            {
                var item = new MenuFlyoutItem { Text = name };
                Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(item, name);
                item.Click += async (_, _) =>
                {
                    // A menu left open while another conversation was chosen must not move the old one.
                    if (open is not { } current || current.Key != row.Key || current.AccountId != row.AccountId) return;
                    await Act(row, Strings.Get("StatusMoved"), r => actions.Move(r, from, folderId));
                };
                MoveMenu.Items.Add(item);
            }
        }
        catch (Exception)
        {
            MoveMenu.Items.Clear();
        }
    }

    // Takes the row out of the list at once, selects its neighbour, then does the work. When the
    // work fails the list is brought back from the core.
    async Task Act(MailRow row, string said, Func<MailRow, Task> work)
    {
        actsBegun++;
        quiet = true;
        MailRow? next;
        try
        {
            next = pager.Remove(row);
            if (next is not null) List.SelectedItem = next;
        }
        finally
        {
            quiet = false;
        }
        var showing = next is not null ? Show(next) : Task.CompletedTask;
        if (next is null) ShowNone();
        acting++;
        try
        {
            await work(row);
            Say(said);
        }
        catch (PartialActionException p)
        {
            stale = true;
            Say(string.Format(Strings.Get("ActionPartial"), p.Done, p.Total));
        }
        catch (Exception)
        {
            stale = true;
            Say(Strings.Get("ActionFailed"));
        }
        finally
        {
            acting--;
        }
        // Brought up to date once nothing is on its way out: after a failure the row is still there, so the last action to finish reloads,
        // and a sync that came in meanwhile is read now.
        if (acting == 0 && stale)
        {
            stale = false;
            await Refresh();
        }
        await showing;
        await UpdateCount();
        AfterLoad();
    }

    async void OnArchive(object sender, RoutedEventArgs e) => await Archive();

    async Task Archive()
    {
        if (open is { } row && role == "inbox") await Act(row, Strings.Get("StatusArchived"), r => actions.Archive(r, role));
    }

    async void OnDelete(object sender, RoutedEventArgs e) => await Delete();

    // In the Trash, delete means for good, and asks first.
    async Task Delete()
    {
        if (open is not { } row) return;
        if (role == "trash") await Forever(row);
        else await Act(row, Strings.Get("StatusTrashed"), r => actions.Trash(r, role));
    }

    async void OnDeleteForever(object sender, RoutedEventArgs e)
    {
        if (open is { } row) await Forever(row);
    }

    async Task Forever(MailRow row)
    {
        if (await Confirm(Strings.Get("ForeverTitle"), Strings.Get(row.Single ? "ForeverBody" : "ForeverBodyThread"), Strings.Get("ForeverDelete")))
            await Act(row, Strings.Get("StatusDeleted"), r => actions.DeleteForever(r, role));
    }

    async void OnEmptyTrash(object sender, RoutedEventArgs e)
    {
        try
        {
            var folders = await actions.TrashFolders();
            if (folders.Count == 0)
            {
                Say(Strings.Get("StatusNoTrash"));
                return;
            }
            var failed = new List<string>();
            var emptied = false;
            var intro = Strings.Get("EmptyTrashBody");
            while (folders.Count > 0)
            {
                var body = intro + string.Concat(folders.Select(f => "\n" + string.Format(Strings.Get("EmptyTrashLine"), f.Address, f.Name, f.Count)));
                if (!await Confirm(Strings.Get("EmptyTrashTitle"), body, Strings.Get("EmptyTrashDo"))) break;
                var result = await actions.EmptyTrash(folders);
                if (result.Grown.Count < folders.Count) emptied = true;
                failed.AddRange(result.Failed);
                folders = result.Grown;
                intro = Strings.Get("EmptyTrashGrewBody");
            }
            if (!emptied) return;
            Say(TrashReport.Status(folders.Select(f => f.Address).ToList(), failed));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
        await Reload();
    }

    async void OnToggleRead(object sender, RoutedEventArgs e)
    {
        if (open is not { } row) return;
        await Quietly(async () =>
        {
            await actions.MarkRead(row, role, row.Unread > 0);
            await Refresh();
        });
        UpdateButtons();
    }

    async void OnFlag(object sender, RoutedEventArgs e)
    {
        if (open is not { } row) return;
        await Quietly(async () =>
        {
            Say(Strings.Get(await actions.Flag(row, role) ? "StatusFlagged" : "StatusUnflagged"));
            await Refresh();
        });
    }

    async Task Quietly(Func<Task> work)
    {
        try
        {
            await work();
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    async void OnUndo(object sender, RoutedEventArgs e) => await Undo();

    async Task Undo()
    {
        try
        {
            switch (await actions.Undo())
            {
                case UndoOutcome.Nothing:
                    Say(Strings.Get("StatusNothingToUndo"));
                    return;
                case UndoOutcome.Running:
                    return;
            }
            Say(Strings.Get("StatusUndone"));
            await Refresh();
        }
        catch (CoreException.Busy)
        {
            Say(Strings.Get("StatusBusy"));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    void OnPopOut(object sender, RoutedEventArgs e)
    {
        if (open is { } row) PopOut(row);
    }

    void OnReply(object sender, RoutedEventArgs e) => Answer(ComposeKind.Reply);

    void OnReplyAll(object sender, RoutedEventArgs e) => Answer(ComposeKind.ReplyAll);

    void OnForward(object sender, RoutedEventArgs e) => Answer(ComposeKind.Forward);

    // The answer is to the newest message of the open row.
    void Answer(ComposeKind kind)
    {
        if (open is not { } row || role == "drafts") return;
        var request = kind == ComposeKind.Forward
            ? ComposeRequest.Forward(row.AccountId, row.MessageId)
            : ComposeRequest.Reply(row.AccountId, row.MessageId, kind == ComposeKind.ReplyAll);
        ComposeWindow.Open(host, settings, request);
    }

    // A saved draft goes back to the compose window instead of the reading window.
    async Task OpenDraft(MailRow row)
    {
        try
        {
            var drafts = await host.Read(core => core.Drafts(row.AccountId));
            if (drafts.FirstOrDefault(d => d.Summary.Id == row.MessageId) is { } draft)
                ComposeWindow.Open(host, settings, ComposeRequest.Reopen(row.AccountId, draft));
            else
                Say(Strings.Get("ActionFailed"));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    // A double tap on empty space in the list opens nothing.
    void OnRowDoubleTapped(object sender, DoubleTappedRoutedEventArgs e)
    {
        if (e.OriginalSource is FrameworkElement { DataContext: MailRow row }) PopOut(row);
    }

    async void PopOut(MailRow row)
    {
        if (role == "drafts")
        {
            await OpenDraft(row);
            return;
        }
        OpenThread(row);
    }

    void OpenThread(MailRow row) => new ThreadWindow(host, settings, row, role, async (shown, shownRole, messages) =>
    {
        await actions.SetSeen(shown, shownRole, messages);
        await Refresh();
    }).Activate();

    async Task<bool> Confirm(string title, string body, string action)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = title,
            Content = new TextBlock { Text = body, TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = action,
            CloseButtonText = Strings.Get("LinkPromptCancel"),
            DefaultButton = ContentDialogButton.Close,
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    // A sentence at the bottom of the reading pane.
    void Say(string text)
    {
        StatusText.Text = text;
        statusClear.Start(TimeSpan.FromSeconds(10), () => StatusText.Text = "");
    }

    void OnKey(object sender, KeyRoutedEventArgs e)
    {
        // A key typed into a box is the box's.
        if (e.OriginalSource is TextBox or PasswordBox or ComboBox or RichEditBox) return;
        var down = Microsoft.UI.Input.InputKeyboardSource.GetKeyStateForCurrentThread;
        var shift = down(VirtualKey.Shift).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down);
        var other = down(VirtualKey.Control).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down)
            || down(VirtualKey.Menu).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down);
        if (shortcuts.Press(e.Key, shift, other) is not { } command) return;
        e.Handled = true;
        // A key held down repeats; only moving along the list is meant to.
        if (e.KeyStatus.WasKeyDown && command is not (MailCommand.NextRow or MailCommand.PreviousRow)) return;
        Run(command);
    }

    void OnCharacter(UIElement sender, CharacterReceivedRoutedEventArgs e)
    {
        if (FocusManager.GetFocusedElement(XamlRoot) is TextBox or PasswordBox or ComboBox or RichEditBox) return;
        if (e.KeyStatus.WasKeyDown || shortcuts.Typed(e.Character) is not { } command) return;
        e.Handled = true;
        Run(command);
    }

    async void Run(MailCommand command)
    {
        switch (command)
        {
            case MailCommand.NextRow: Move(1); break;
            case MailCommand.PreviousRow: Move(-1); break;
            case MailCommand.Open:
                if (open is { } row && role == "drafts") await OpenDraft(row);
                else if (open is not null) thread.FocusFirst();
                break;
            case MailCommand.Back: List.Focus(FocusState.Keyboard); break;
            case MailCommand.Archive: await Archive(); break;
            case MailCommand.Delete: await Delete(); break;
            case MailCommand.Flag: OnFlag(this, new RoutedEventArgs()); break;
            case MailCommand.MarkRead: if (open is { Unread: > 0 }) OnToggleRead(this, new RoutedEventArgs()); break;
            case MailCommand.MarkUnread: if (open is { Unread: 0 }) OnToggleRead(this, new RoutedEventArgs()); break;
            case MailCommand.Undo: await Undo(); break;
            case MailCommand.Reply: Answer(ComposeKind.Reply); break;
            case MailCommand.ReplyAll: Answer(ComposeKind.ReplyAll); break;
            case MailCommand.Forward: Answer(ComposeKind.Forward); break;
            case MailCommand.Compose: window.NewMail(); break;
            case MailCommand.GoInbox: SetRole("inbox"); break;
            case MailCommand.GoSent: SetRole("sent"); break;
            case MailCommand.GoDrafts: SetRole("drafts"); break;
            case MailCommand.GoArchive: SetRole("archive"); break;
        }
    }

    void Move(int by)
    {
        var at = Math.Clamp(List.SelectedIndex + by, 0, pager.Items.Count - 1);
        if (pager.Items.Count == 0 || at == List.SelectedIndex && List.SelectedIndex >= 0) return;
        List.SelectedIndex = at;
        List.ScrollIntoView(List.SelectedItem);
    }
}
