using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using uniffi.lazymail_core;

namespace LazyMail;

public sealed partial class OrganizePage : Page
{
    // The folder of mail the organizer is unsure about; nothing moves into it.
    const string Unsure = "Unsure";
    const int ShownSenders = 40;

    readonly OrganizeFlow flow = new();
    readonly HashSet<long> unticked = [];
    CoreHost host = null!;
    LocalSettings settings = null!;
    AccountInfo[] accounts = [];
    string accountId = "";
    AiEngineInfo? engine;
    OrganizePlan? plan;
    bool busy;
    bool stoppable;
    bool filling;

    public OrganizePage() => InitializeComponent();

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        var args = (PageArgs)e.Parameter;
        host = args.Host;
        settings = args.Settings;
        host.Event += OnEvent;
        if (App.Running?.Automation is { } automation) automation.Scheduler.Passed += OnPassed;
        await Guard(async () =>
        {
            accounts = await host.Read(core => core.Accounts());
            if (accounts.Length == 0)
            {
                Status.Text = Strings.Get("OrganizeNoAccount");
                UpdateEnabled();
                return;
            }
            filling = true;
            foreach (var account in accounts)
                AccountPicker.Items.Add(new ComboBoxItem { Content = account.Address, Tag = account.Id });
            AccountPicker.SelectedIndex = 0;
            filling = false;
            AccountPicker.Visibility = accounts.Length > 1 ? Visibility.Visible : Visibility.Collapsed;
            accountId = accounts[0].Id;
            await RefreshAll();
        });
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        host.Event -= OnEvent;
        if (App.Running?.Automation is { } automation) automation.Scheduler.Passed -= OnPassed;
    }

    async void OnAccountChanged(object sender, SelectionChangedEventArgs e)
    {
        if (filling || AccountPicker.SelectedItem is not ComboBoxItem { Tag: string id }) return;
        accountId = id;
        flow.PlanChanged();
        LookResult.Text = LabelResult.Text = MoveResult.Text = "";
        await Guard(RefreshAll);
    }

    void OnEvent(CoreEvent e)
    {
        switch (e)
        {
            case CoreEvent.OrganizeProgress p when p.AccountId == accountId:
                Progress.Maximum = Math.Max(1u, p.Total);
                Progress.Value = p.Done;
                Status.Text = string.Format(Strings.Get("Phase" + p.Phase), p.Done, p.Total);
                break;
            case CoreEvent.FolderSynced s when s.AccountId == accountId && !busy:
                _ = Guard(RefreshPlan);
                break;
        }
    }

    // New mail got proposals in the background.
    void OnPassed(string id, AutomationReport report)
    {
        if (id == accountId && report.Model is AutomationModel.Ran && !busy) _ = Guard(RefreshProposals);
    }

    // Shows what the core refused instead of letting it end the app.
    async Task Guard(Func<Task> work)
    {
        try
        {
            await work();
        }
        catch (Exception e)
        {
            Problem.Message = EngineNotice.ProblemKey(e) is { } key ? Strings.Get(key) : e.Message;
            Problem.IsOpen = true;
        }
    }

    // One job at a time: the core refuses a second one on an account anyway.
    async Task Run(Func<Task> work, bool canStop = false)
    {
        if (busy) return;
        busy = true;
        stoppable = canStop;
        Problem.IsOpen = false;
        UpdateEnabled();
        try
        {
            await Guard(work);
        }
        finally
        {
            busy = false;
            Status.Text = "";
            UpdateEnabled();
        }
    }

    void UpdateEnabled()
    {
        // The page is read-only while a job runs; only Stop works.
        Scroller.IsEnabled = !busy;
        Bar.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        StopButton.Visibility = stoppable ? Visibility.Visible : Visibility.Collapsed;
        var ready = accountId != "";
        LookButton.IsEnabled = CheckNewButton.IsEnabled = ready;
        LabelButton.IsEnabled = ready && plan is not null && flow.CanLabel(plan);
        MoveButton.IsEnabled = ready && plan is not null && flow.CanMove(plan);
        UndoAllButton.IsEnabled = UndoRows.Children.Count > 0;
    }

    async Task RefreshAll()
    {
        await RefreshEngine();
        await RefreshPlan();
        await RefreshProtected();
        await RefreshUnsure();
        await RefreshUndo();
        await RefreshProposals();
    }

    async Task RefreshEngine()
    {
        var tasks = await host.Read(core => core.AiTaskEngines());
        var id = tasks.FirstOrDefault(t => t.Task == "organize")?.EngineId ?? "hosted";
        engine = (await host.Read(core => core.AiEngines())).FirstOrDefault(e => e.Id == id);
        EngineLine.Text = (engine?.Class ?? AiEngineClass.Hosted) switch
        {
            AiEngineClass.Local => string.Format(Strings.Get("EngineLocal"), engine!.Label),
            AiEngineClass.Cloud => string.Format(Strings.Get("EngineCloud"), engine!.Label),
            _ => Strings.Get("EngineHosted"),
        };
    }

    // Folder names the person can sort into, without Unsure.
    IEnumerable<string> Categories => plan?.Folders.Where(f => f.Moves).Select(f => f.Name) ?? [];

    async Task RefreshPlan()
    {
        var id = accountId;
        plan = await host.Read(core => core.OrganizePlan(id));
        PlanRows.Children.Clear();
        foreach (var folder in plan.Folders)
        {
            var name = folder.Name;
            var text = string.Format(Strings.Get(folder.Moves ? "PlanRow" : "PlanRowUnsure"), name, Count("Senders", folder.Senders), Count("Messages", folder.Messages));
            if (!folder.Moves)
            {
                PlanRows.Children.Add(Row(Text(text)));
                continue;
            }
            PlanRows.Children.Add(Row(
                Text(text),
                Small(Strings.Get("RenameFolder"), string.Format(Strings.Get("RenameFolderName"), name), () => Rename(name)),
                Small(Strings.Get("RemoveFolder"), string.Format(Strings.Get("RemoveFolderName"), name), () => Remove(name))));
        }
        PlanTotals.Text = string.Format(Strings.Get("PlanTotals"), plan.Protected, plan.Flagged, plan.Undecided);

        var chosen = SampleLabel.SelectedItem as string;
        SampleLabel.Items.Clear();
        foreach (var name in Categories) SampleLabel.Items.Add(name);
        SampleLabel.SelectedItem = chosen is not null && Categories.Contains(chosen) ? chosen : Categories.FirstOrDefault();

        var left = RefreshUnfinished();
        MoveSummary.Text = string.Format(Strings.Get("MoveSummary"), Count("Messages", MoveCount()));
        await left;
        UpdateEnabled();
    }

    uint FlowToMove() => plan is null ? 0 : OrganizeFlow.ToMove(plan);

    uint MoveCount() => flow.LabelsApplied ? flow.LabelledToMove : FlowToMove();

    // A run that stopped or lost its connection waits for Continue.
    async Task RefreshUnfinished()
    {
        var id = accountId;
        var runs = await host.Read(core => core.OrganizeUnfinishedRuns(id));
        var waiting = runs.Sum(r => (long)r.Pending);
        ContinueButton.Visibility = waiting > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (waiting > 0) MoveResult.Text = string.Format(Strings.Get("MovesWaiting"), Count("Messages", waiting));
    }

    async Task RefreshProtected()
    {
        var id = accountId;
        var senders = await host.Read(core => core.OrganizeProtected(id));
        var added = (await host.Read(core => core.OrganizeSettings(id))).ProtectedAdd;
        ProtectedExpander.Header = string.Format(Strings.Get("ProtectedHeader"), senders.Length);
        ProtectedRows.Children.Clear();
        foreach (var entry in added)
        {
            var own = entry;
            ProtectedRows.Children.Add(Row(
                Text(string.Format(Strings.Get("AddedRow"), own)),
                Small(Strings.Get("Unprotect"), string.Format(Strings.Get("UnprotectName"), own), () => Unprotect(own))));
        }
        foreach (var s in senders.Take(ShownSenders))
        {
            var address = s.Address;
            var entry = OrganizeFlow.UnprotectEntry(address, s.Reason, added);
            var who = s.Name == "" ? address : $"{s.Name} <{address}>";
            ProtectedRows.Children.Add(Row(
                Text(string.Format(Strings.Get("ProtectedRow"), who, Strings.Get("Reason" + s.Reason), Count("Messages", s.Count))),
                Small(entry == address.Trim().ToLowerInvariant() ? Strings.Get("Unprotect") : string.Format(Strings.Get("UnprotectName"), entry), string.Format(Strings.Get("UnprotectName"), entry), () => Unprotect(entry))));
        }
        if (senders.Length > ShownSenders)
            ProtectedRows.Children.Add(Text(string.Format(Strings.Get("AndMore"), senders.Length - ShownSenders)));
    }

    async Task RefreshUnsure()
    {
        var id = accountId;
        var senders = await host.Read(core => core.OrganizeUnsure(id));
        UnsureExpander.Header = string.Format(Strings.Get("UnsureHeader"), senders.Length);
        UnsureRows.Children.Clear();
        foreach (var s in senders.Take(ShownSenders))
        {
            var address = s.Address;
            var menu = new MenuFlyout();
            foreach (var category in Categories)
            {
                var item = new MenuFlyoutItem { Text = category };
                var chosen = category;
                item.Click += async (_, _) => await Run(() => CorrectSender(address, chosen));
                menu.Items.Add(item);
            }
            var button = new DropDownButton { Content = Strings.Get("SortInto"), Flyout = menu };
            AutomationProperties.SetName(button, string.Format(Strings.Get("SortIntoName"), address));
            UnsureRows.Children.Add(Row(
                Text(string.Format(Strings.Get("UnsureRow"), address, Count("Messages", s.Count), string.Join("; ", s.Subjects.Take(2)))),
                button));
        }
        if (senders.Length > ShownSenders)
            UnsureRows.Children.Add(Text(string.Format(Strings.Get("AndMore"), senders.Length - ShownSenders)));
    }

    async Task RefreshUndo()
    {
        var id = accountId;
        var batches = await host.Read(core => core.OrganizeUndoBatches(id));
        UndoRows.Children.Clear();
        foreach (var run in OrganizeFlow.UndoRuns(batches))
        {
            var r = run.Run;
            var when = DateTimeOffset.FromUnixTimeSeconds(run.Created).ToLocalTime().ToString("g");
            UndoRows.Children.Add(Row(
                Text(string.Format(Strings.Get("UndoRow"), Count("Moves", run.Moves), Count("Labels", run.Labels), when)),
                Small(Strings.Get("UndoOne"), string.Format(Strings.Get("UndoOneName"), when), () => Undo(r))));
        }
        UpdateEnabled();
    }

    async Task RefreshProposals()
    {
        var id = accountId;
        ShowProposals(await host.Read(core => core.OrganizeProposals(id)));
    }

    // Look

    async void OnLook(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var (go, through) = await ConfirmEngine(propose: false);
        if (!go) return;
        var id = accountId;
        var report = await host.Write(id, core => core.OrganizeLook(id, through));
        flow.PlanChanged();
        LookResult.Text = string.Format(
            Strings.Get(report.Stopped ? "LookStopped" : "LookDone"), report.Decided, report.Mixed, report.Protected, report.Unanswered);
        await RefreshAll();
    }, canStop: true);

    void OnStop(object sender, RoutedEventArgs e)
    {
        var id = accountId;
        _ = host.Read(core =>
        {
            core.OrganizeCancel(id);
            return 0;
        });
    }

    // Before mail goes to a hosted or cloud engine the person sees who receives it and what it
    // can cost (section 14, promise 4). The estimate refuses an account that was never allowed,
    // so the first notice asks for that and then shows the cost. The answer carries the arrival
    // number the shown estimate counted through: the request must not cover mail that synced in
    // while the dialog was open. None when no estimate was shown.
    async Task<(bool Go, long? Through)> ConfirmEngine(bool propose)
    {
        var id = accountId;
        // The account may have been removed since the page opened.
        accounts = await host.Read(core => core.Accounts());
        if (accounts.FirstOrDefault(a => a.Id == id)?.Address is not { } address) return (false, null);
        await RefreshEngine();
        var kind = engine?.Class ?? AiEngineClass.Hosted;
        var seenKey = EngineNotice.SeenKey(kind, address);
        if (EngineNotice.Needed(kind, seenKey is not null && settings.Get(seenKey, false)) == NoticeStep.Go) return (true, null);

        OrganizeEstimate shown;
        var allowedHere = false;
        try
        {
            shown = await Estimate(id, propose);
        }
        catch (CoreException e) when (EngineNotice.AccountNotAllowed(e))
        {
            var who = engine is null || kind == AiEngineClass.Hosted ? Strings.Get("RecipientHosted") : engine.Label;
            if (!await Confirm(Strings.Get("ConsentTitle"), string.Format(Strings.Get("ConsentBody"), address, who), Strings.Get("ConsentAllow")))
                return (false, null);
            await SetAllowsCloud(id, true);
            try
            {
                shown = await Estimate(id, propose);
            }
            catch
            {
                await SetAllowsCloud(id, false);
                throw;
            }
            // Cancelling the cost dialog takes the permission back.
            allowedHere = true;
        }
        var estimate = shown.Estimate;
        // Nothing leaves the computer when no new mail needs the model.
        if (propose && estimate.ItemsSent == 0) return (true, shown.Through);
        var recipient = estimate.Class == AiEngineClass.Cloud && estimate.Recipient != ""
            ? estimate.Recipient
            : estimate.Class == AiEngineClass.Cloud ? estimate.Engine : Strings.Get("RecipientHostedModel");
        var cost = EngineNotice.Cost(estimate.MaxCostUsd);
        var body = string.Format(Strings.Get("CostBody"), recipient, Count("Emails", estimate.ItemsSent), address,
            cost is null ? Strings.Get("CostUnknown") : string.Format(Strings.Get("CostUpTo"), cost));
        if (!await Confirm(Strings.Get("CostTitle"), body, Strings.Get("CostStart")))
        {
            if (allowedHere) await SetAllowsCloud(id, false);
            return (false, null);
        }
        if (seenKey is not null) settings.Set(seenKey, true);
        return (true, shown.Through);
    }

    Task SetAllowsCloud(string id, bool allowed) => host.Write(id, core =>
    {
        core.AiSetAccountAllowsCloud(id, allowed);
        return 0;
    });

    Task<OrganizeEstimate> Estimate(string id, bool propose) =>
        host.Read(core => propose ? core.OrganizeEstimatePropose(id) : core.OrganizeEstimate(id));

    static string Count(string noun, long n) => n == 1 ? Strings.Get(noun + "One") : string.Format(Strings.Get(noun), n);

    // Plan

    async void OnAddFolder(object sender, RoutedEventArgs e)
    {
        var name = NewFolder.Text.Trim();
        if (name == "") return;
        await Run(async () =>
        {
            var id = accountId;
            await host.Write(id, core => core.OrganizeAddFolder(id, name));
            NewFolder.Text = "";
            flow.PlanChanged();
            await RefreshPlan();
        });
    }

    async Task Rename(string name)
    {
        var box = new TextBox { Text = name };
        AutomationProperties.SetName(box, Strings.Get("RenameBoxName"));
        var dialog = Dialog(Strings.Get("RenameTitle"), box, Strings.Get("RenameFolder"));
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || box.Text.Trim() is not { Length: > 0 } renamed || renamed == name) return;
        await Run(async () =>
        {
            var id = accountId;
            await host.Write(id, core => core.OrganizeRenameFolder(id, name, renamed));
            flow.PlanChanged();
            await RefreshAll();
        });
    }

    async Task Remove(string name)
    {
        if (!await Confirm(string.Format(Strings.Get("RemoveTitle"), name), Strings.Get("RemoveBody"), Strings.Get("RemoveFolder"))) return;
        await Run(async () =>
        {
            var id = accountId;
            await host.Write(id, core => core.OrganizeRemoveFolder(id, name));
            flow.PlanChanged();
            await RefreshAll();
        });
    }

    // Protected

    async void OnProtect(object sender, RoutedEventArgs e)
    {
        var entry = NewProtected.Text.Trim();
        if (entry == "") return;
        await Run(async () =>
        {
            var id = accountId;
            await host.Write(id, core => core.OrganizeProtect(id, entry));
            NewProtected.Text = "";
            flow.PlanChanged();
            await RefreshPlan();
            await RefreshProtected();
        });
    }

    async void OnUnprotect(object sender, RoutedEventArgs e)
    {
        var entry = NewProtected.Text.Trim();
        if (entry == "") return;
        await Unprotect(entry);
        NewProtected.Text = "";
    }

    Task Unprotect(string entry) => Run(async () =>
    {
        var id = accountId;
        await host.Write(id, core => core.OrganizeUnprotect(id, entry));
        flow.PlanChanged();
        await RefreshPlan();
        await RefreshProtected();
    });

    // Labels

    async void OnLabel(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var id = accountId;
        var through = plan?.Through ?? 0;
        var toMove = FlowToMove();
        var report = await host.Write(id, core => core.OrganizeApplyLabels(id));
        LabelResult.Text = string.Format(Strings.Get(report.Local ? "LabelsDoneLocal" : "LabelsDone"), Count("Messages", report.Labelled), report.Already, report.Skipped);
        if (!report.Stopped) flow.LabelsDone(through, toMove);
        await RefreshPlan();
    }, canStop: true);

    async void OnSample(object sender, RoutedEventArgs e)
    {
        if (SampleLabel.SelectedItem is not string label) return;
        await Run(async () =>
        {
            var id = accountId;
            var samples = await host.Read(core => core.OrganizeSample(id, label, 5));
            SampleRows.Children.Clear();
            foreach (var s in samples)
            {
                var box = new ComboBox { MinWidth = 160 };
                AutomationProperties.SetName(box, string.Format(Strings.Get("SortIntoName"), s.Address));
                foreach (var category in Categories) box.Items.Add(category);
                box.SelectedItem = label;
                var row = Row(Text(string.Format(Strings.Get("SampleRow"), s.Address, s.Subject)), box);
                var messageId = s.MessageId;
                box.SelectionChanged += async (_, _) =>
                {
                    if (box.SelectedItem is not string category || category == label) return;
                    await Run(async () =>
                    {
                        await host.Write(id, core =>
                        {
                            core.OrganizeCorrectMessage(id, messageId, category);
                            return 0;
                        });
                        SampleRows.Children.Remove(row);
                        flow.PlanChanged();
                        await RefreshPlan();
                    });
                };
                SampleRows.Children.Add(row);
            }
        });
    }

    // Moves and Undo

    async void OnMove(object sender, RoutedEventArgs e)
    {
        if (plan is null) return;
        var seen = plan;
        var folders = seen.Folders.Count(f => f.Moves && f.Messages > f.InPlace);
        if (!await Confirm(Strings.Get("MoveTitle"), string.Format(Strings.Get("MoveBody"), Count("Messages", MoveCount()), Count("Folders", folders)), Strings.Get("MoveButtonShort")))
            return;
        await Run(async () =>
        {
            var id = accountId;
            // The plan the labels went on: mail that arrived since has no label and gets proposals.
            var through = flow.LabelledThrough;
            var run = await host.Write(id, core => core.OrganizeQueueMoves(id, through));
            if (run is null)
                MoveResult.Text = Strings.Get("NothingToMove");
            else
                await DoMoves(run.Value);
            flow.PlanChanged();
            await RefreshAll();
        }, canStop: true);
    }

    async void OnContinue(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var id = accountId;
        foreach (var run in await host.Read(core => core.OrganizeUnfinishedRuns(id)))
            await DoMoves(run.Run);
        await RefreshAll();
    }, canStop: true);

    // A run goes in batches; asking again continues it until nothing waits or it stops.
    async Task DoMoves(long run)
    {
        var id = accountId;
        uint moved = 0, skipped = 0, failed = 0, pending;
        while (true)
        {
            var report = await host.Write(id, core => core.OrganizeRunMoves(id, run));
            moved += report.Moved;
            skipped += report.Skipped;
            failed += report.Failed;
            pending = report.Pending;
            if (report.Stopped || pending == 0 || report.Moved + report.Skipped + report.Failed == 0) break;
        }
        MoveResult.Text = string.Format(Strings.Get("MovesDone"), Count("Messages", moved), Count("Messages", skipped), Count("Messages", failed), Count("Messages", pending));
    }

    async void OnUndoAll(object sender, RoutedEventArgs e)
    {
        if (!await Confirm(Strings.Get("UndoAllTitle"), Strings.Get("UndoAllBody"), Strings.Get("UndoOne"))) return;
        await Run(() => DoUndo(null), canStop: true);
    }

    Task Undo(long run) => Run(() => DoUndo(run), canStop: true);

    async Task DoUndo(long? run)
    {
        var id = accountId;
        var report = await host.Write(id, core => core.OrganizeUndoAll(id, run));
        MoveResult.Text = string.Format(Strings.Get("UndoDone"), report.Restored, report.Skipped.Length);
        flow.PlanChanged();
        await RefreshAll();
    }

    // Not sure

    async Task CorrectSender(string address, string category)
    {
        var id = accountId;
        await host.Write(id, core =>
        {
            core.OrganizeCorrectSender(id, address, category);
            return 0;
        });
        flow.PlanChanged();
        await RefreshPlan();
        await RefreshUnsure();
    }

    // New mail

    async void OnCheckNew(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var (go, through) = await ConfirmEngine(propose: true);
        if (!go) return;
        var id = accountId;
        ShowProposals(await host.Write(id, core => core.OrganizePropose(id, through)));
    });

    void ShowProposals(IReadOnlyList<OrganizeProposal> proposals)
    {
        // A refresh while the person is choosing keeps what they unticked.
        unticked.IntersectWith(proposals.Select(p => p.MessageId));
        ProposalRows.Children.Clear();
        foreach (var p in proposals)
        {
            var id = accountId;
            var messageId = p.MessageId;
            var pick = new CheckBox { IsChecked = !unticked.Contains(messageId), MinWidth = 0 };
            AutomationProperties.SetName(pick, string.Format(Strings.Get("ProposalPick"), p.Address, p.Subject));
            pick.Checked += (_, _) => unticked.Remove(messageId);
            pick.Unchecked += (_, _) => unticked.Add(messageId);
            var box = new ComboBox { MinWidth = 160 };
            AutomationProperties.SetName(box, string.Format(Strings.Get("SortIntoName"), p.Address));
            foreach (var category in Categories) box.Items.Add(category);
            box.SelectedItem = p.Category;
            box.SelectionChanged += async (_, _) =>
            {
                if (box.SelectedItem is not string category) return;
                await Guard(() => host.Write(id, core =>
                {
                    core.OrganizeChangeProposal(id, messageId, category);
                    return 0;
                }));
            };
            var row = Row(Text(string.Format(Strings.Get("ProposalRow"), p.Address, p.Subject)), box);
            row.Children.Insert(0, pick);
            ProposalRows.Children.Add(new ContentControl { Style = Themed("AlazyProposal"), Content = row });
        }
        NoProposals.Visibility = proposals.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        ProposalButtons.Visibility = proposals.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
        shown = proposals;
    }

    IReadOnlyList<OrganizeProposal> shown = [];

    List<long> CheckedProposals() =>
        shown.Select(p => p.MessageId).Where(m => !unticked.Contains(m)).ToList();

    async void OnConfirmProposals(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var chosen = CheckedProposals();
        if (chosen.Count == 0) return;
        var id = accountId;
        var run = await host.Write(id, core => core.OrganizeConfirmProposals(id, chosen.ToArray()));
        if (run is not null) await DoMoves(run.Value);
        flow.PlanChanged();
        await RefreshAll();
    }, canStop: true);

    async void OnDismissProposals(object sender, RoutedEventArgs e) => await Run(async () =>
    {
        var chosen = CheckedProposals();
        if (chosen.Count == 0) return;
        var id = accountId;
        await host.Write(id, core =>
        {
            core.OrganizeDismissProposals(id, chosen.ToArray());
            return 0;
        });
        await RefreshProposals();
    });

    // Building blocks

    static TextBlock Text(string text) => new()
    {
        Text = text,
        Style = Themed("AlazyBody"),
        VerticalAlignment = VerticalAlignment.Center,
    };

    static Style Themed(string key) => (Style)Application.Current.Resources[key];

    static Button Small(string content, string name, Func<Task> click)
    {
        var button = new Button { Content = content, Style = Themed("AlazyQuietButton") };
        AutomationProperties.SetName(button, name);
        button.Click += async (_, _) => await click();
        return button;
    }

    // A line of text that takes the room, with controls after it.
    static StackPanel Row(UIElement first, params UIElement[] rest)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        row.Children.Add(first);
        foreach (var element in rest) row.Children.Add(element);
        return row;
    }

    ContentDialog Dialog(string title, object content, string primary) => new()
    {
        XamlRoot = XamlRoot,
        Title = title,
        Content = content,
        PrimaryButtonText = primary,
        CloseButtonText = Strings.Get("Cancel"),
        DefaultButton = ContentDialogButton.Close,
    };

    async Task<bool> Confirm(string title, string body, string primary) =>
        await Dialog(title, new TextBlock { Text = body, TextWrapping = TextWrapping.Wrap }, primary).ShowAsync() == ContentDialogResult.Primary;
}
