using System.Globalization;
using System.Text.RegularExpressions;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using uniffi.lazymail_core;
using static LazyMail.PageParts;

namespace LazyMail;

// The person's rules, the ones written to the mail server, unsubscribing, archiving by sender and
// the daily newsletter digest (section 14). Rules run by themselves; this page only edits them.
public sealed partial class RulesPage : Page
{
    CoreHost host = null!;
    LocalSettings settings = null!;
    AccountInfo[] accounts = [];
    string accountId = "";
    RuleInfo[] rules = [];
    bool filling;
    bool busy;

    public RulesPage() => InitializeComponent();

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        var args = (PageArgs)e.Parameter;
        host = args.Host;
        settings = args.Settings;
        await Guard(async () =>
        {
            accounts = await host.Read(core => core.Accounts());
            if (accounts.Length == 0)
            {
                Status.Text = Strings.Get("RulesNoAccount");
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

    async void OnAccountChanged(object sender, SelectionChangedEventArgs e)
    {
        if (filling || AccountPicker.SelectedItem is not ComboBoxItem { Tag: string id }) return;
        accountId = id;
        Status.Text = DigestStatus.Text = "";
        await Guard(RefreshAll);
    }

    // Shows what the core refused instead of letting it end the app.
    async Task Guard(Func<Task> work)
    {
        try
        {
            Problem.IsOpen = false;
            await work();
        }
        catch (Exception e)
        {
            Problem.Message = EngineNotice.ProblemKey(e) is { } key ? Strings.Get(key) : e.Message;
            Problem.IsOpen = true;
        }
    }

    // One action at a time; the page is read-only while it runs.
    async Task Run(Func<Task> work)
    {
        if (busy) return;
        busy = true;
        Scroller.IsEnabled = false;
        try
        {
            await Guard(work);
        }
        finally
        {
            busy = false;
            Scroller.IsEnabled = true;
        }
    }

    async Task RefreshAll()
    {
        await RefreshRules();
        await RefreshFilters();
        await RefreshDigestDays();
    }

    // Rules

    async Task RefreshRules()
    {
        rules = await host.Read(core => core.Rules());
        NoRules.Visibility = rules.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        RuleRows.Children.Clear();
        ServerChoices.Children.Clear();
        var address = accounts.FirstOrDefault(a => a.Id == accountId)?.Address ?? "";
        foreach (var rule in rules)
        {
            RuleRows.Children.Add(RuleRow(rule));
            // The server of one account only takes the rules that are only for that account.
            if (!string.Equals(rule.Conditions.AccountAddress, address, StringComparison.OrdinalIgnoreCase)) continue;
            var choice = new CheckBox { Content = rule.Name, IsChecked = rule.OnServer, Tag = rule.Id };
            AutomationProperties.SetName(choice, string.Format(Strings.Get("ServerChoiceName"), rule.Name));
            ServerChoices.Children.Add(choice);
        }
    }

    UIElement RuleRow(RuleInfo rule)
    {
        var (when, then) = RuleDraft.Describe(rule, Strings.Get);
        var title = rule.Name + (rule.Enabled ? "" : Strings.Get("RuleOff")) + (rule.OnServer ? Strings.Get("RuleOnServer") : "");
        var panel = new StackPanel { Spacing = 2 };
        panel.Children.Add(Text(title, "AlazyHeading"));
        panel.Children.Add(Text(string.Format(Strings.Get("RuleSummary"), when, then), "AlazyBodySecondary"));
        var name = rule.Name;
        var buttons = new List<UIElement>();
        if (rule.OnServer)
        {
            buttons.Add(Small(Strings.Get("RuleRelease"), string.Format(Strings.Get("RuleReleaseName"), name), () => Release(rule), "RuleRelease"));
            panel.Children.Add(Text(Strings.Get("RuleServerNote"), "AlazyCaption"));
        }
        else
        {
            buttons.Add(Small(
                Strings.Get(rule.Enabled ? "RuleTurnOff" : "RuleTurnOn"),
                string.Format(Strings.Get(rule.Enabled ? "RuleTurnOffName" : "RuleTurnOnName"), name),
                () => SetEnabled(rule, !rule.Enabled),
                "RuleToggle"));
            if (RuleDraft.Of(rule) is not null)
                buttons.Add(Small(Strings.Get("RuleEdit"), string.Format(Strings.Get("RuleEditName"), name), () => Run(() => Edit(RuleDraft.Of(rule)!)), "RuleEdit"));
            buttons.Add(Small(Strings.Get("RuleRemove"), string.Format(Strings.Get("RuleRemoveName"), name), () => Remove(rule), "RuleRemove"));
        }
        var line = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var button in buttons) line.Children.Add(button);
        panel.Children.Add(line);
        return panel;
    }

    Task SetEnabled(RuleInfo rule, bool on) => Run(async () =>
    {
        await host.Write(CoreHost.SettingsQueue, core => core.RuleSetEnabled(rule.Id, on));
        await RefreshRules();
    });

    Task Remove(RuleInfo rule) => Run(async () =>
    {
        if (!await Confirm(XamlRoot, string.Format(Strings.Get("RuleRemoveTitle"), rule.Name), Strings.Get("RuleRemoveBody"), Strings.Get("RuleRemove"))) return;
        await host.Write(CoreHost.SettingsQueue, core => core.RuleRemove(rule.Id));
        await RefreshRules();
    });

    void OnNewRule(object sender, RoutedEventArgs e) => _ = Run(() => Edit(new RuleDraft()));

    async Task Edit(RuleDraft draft)
    {
        var form = new RuleForm(draft, accounts);
        var dialog = Dialog(XamlRoot, Strings.Get(draft.Id == "" ? "RuleNewTitle" : "RuleEditTitle"), new ScrollViewer { Content = form.Panel, MaxHeight = 520 }, Strings.Get("Save"));
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            var deferral = args.GetDeferral();
            try
            {
                form.Read();
                if (draft.Problem() is { } missing)
                {
                    form.Fail(Strings.Get(missing));
                    args.Cancel = true;
                    return;
                }
                await host.Write(CoreHost.SettingsQueue, core => core.RuleSave(draft.ToRule()));
            }
            catch (Exception e)
            {
                form.Fail(e.Message);
                args.Cancel = true;
            }
            finally
            {
                deferral.Complete();
            }
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary) await RefreshRules();
    }

    Task Release(RuleInfo rule) => Run(async () =>
    {
        if (!await Confirm(XamlRoot, string.Format(Strings.Get("RuleReleaseTitle"), rule.Name), Strings.Get("RuleReleaseBody"), Strings.Get("RuleRelease"))) return;
        var note = await host.Write(CoreHost.SettingsQueue, core => core.RuleReleaseHere(rule.Id));
        Status.Text = note == "" ? Strings.Get("RuleReleased") : string.Format(Strings.Get("RuleReleasedBy"), note);
        await RefreshRules();
    });

    // Rules on the server

    async Task RefreshFilters()
    {
        var id = accountId;
        FilterRows.Children.Clear();
        try
        {
            var filters = await host.Read(core => core.RulesServerFilters(id));
            FiltersExpander.Header = string.Format(Strings.Get("FiltersHeader"), filters.Length);
            foreach (var f in filters)
                FilterRows.Children.Add(Text(string.Format(Strings.Get(f.Enabled ? "FilterRow" : "FilterRowOff"), f.Name, f.Detail)));
            ServerPlanButton.IsEnabled = true;
        }
        catch (CoreException.Unsupported)
        {
            // Nothing here for an account whose server cannot run rules.
            FiltersExpander.Header = Strings.Get("FiltersNone");
            ServerPlanButton.IsEnabled = false;
        }
        catch (CoreException e)
        {
            FiltersExpander.Header = string.Format(Strings.Get("FiltersFailed"), e.Message);
            ServerPlanButton.IsEnabled = false;
        }
    }

    // Shows what would be written, and writes it only after the person says yes.
    void OnServerPlan(object sender, RoutedEventArgs e) => _ = Run(async () =>
    {
        var id = accountId;
        var chosen = ServerChoices.Children.OfType<CheckBox>().Where(c => c.IsChecked == true).Select(c => (string)c.Tag).ToArray();
        var release = ServerChoices.Children.OfType<CheckBox>().Where(c => c.IsChecked != true && rules.Any(r => r.Id == (string)c.Tag && r.OnServer)).Select(c => (string)c.Tag).ToArray();
        var plan = await host.Read(core => core.RulesServerPlan(id, chosen, release));
        var body = new StackPanel { Spacing = 6 };
        body.Children.Add(Text(plan.Rules.Length == 0 ? Strings.Get("PlanNoRules") : string.Format(Strings.Get("PlanRules"), string.Join(", ", RuleDraft.Names(rules, plan.Rules)))));
        if (plan.BackToComputer.Length > 0)
            body.Children.Add(Text(string.Format(Strings.Get("PlanBack"), string.Join(", ", RuleDraft.Names(rules, plan.BackToComputer)))));
        foreach (var stay in plan.Stays)
            body.Children.Add(Text(string.Format(Strings.Get("PlanStays"), RuleDraft.Names(rules, [stay.RuleId])[0], stay.Reason)));
        if (plan.GraphRules.Length > 0)
            body.Children.Add(Text(string.Format(Strings.Get("PlanGraph"), string.Join(", ", plan.GraphRules))));
        if (plan.Script is { } script)
            body.Children.Add(new TextBox { Text = script, IsReadOnly = true, AcceptsReturn = true, MaxHeight = 220, FontFamily = new Microsoft.UI.Xaml.Media.FontFamily("Consolas") });
        body.Children.Add(Text(Strings.Get("PlanOutlookNote"), "AlazyCaption"));
        var dialog = Dialog(XamlRoot, Strings.Get("PlanTitle"), new ScrollViewer { Content = body, MaxHeight = 480 }, Strings.Get("PlanWrite"));
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        var left = await host.Write(CoreHost.SettingsQueue, core => core.RulesServerApply(id, chosen, release));
        Status.Text = left.Length == 0 ? Strings.Get("PlanWritten") : string.Format(Strings.Get("PlanWrittenLeft"), string.Join(", ", left));
        await RefreshRules();
        await RefreshFilters();
    });

    // Archive by sender

    void OnArchive(object sender, RoutedEventArgs e) => _ = Run(() => ArchiveFrom(ArchiveSender.Text.Trim()));

    async Task ArchiveFrom(string sender)
    {
        if (sender == "") return;
        var id = accountId;
        var offer = await host.Read(core => core.ArchiveOffer(id, sender));
        if (offer.Count == 0)
        {
            Status.Text = string.Format(Strings.Get("ArchiveNothing"), offer.Sender);
            return;
        }
        var body = string.Format(Strings.Get("ArchiveBody"), Count("Messages", offer.Count), offer.Sender, offer.Folder)
            + (offer.KeptFlagged > 0 ? " " + string.Format(Strings.Get("ArchiveKept"), Count("Messages", offer.KeptFlagged)) : "");
        if (!await Confirm(XamlRoot, Strings.Get("ArchiveTitle"), body, Strings.Get("ArchivePrimary"))) return;
        var done = await host.Write(id, core => core.ArchiveSender(id, sender));
        Status.Text = string.Format(Strings.Get("ArchiveDone"), Count("Messages", done.Moved), done.Failed.Length);
    }

    // Digest

    async Task RefreshDigestDays()
    {
        var id = accountId;
        var days = await host.Read(core => core.DigestDays(id, 30));
        filling = true;
        DigestDay.Items.Clear();
        foreach (var day in days) DigestDay.Items.Add(day);
        DigestDay.SelectedIndex = days.Length > 0 ? 0 : -1;
        filling = false;
        await ShowDigest();
    }

    async void OnDigestDayChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!filling) await Guard(ShowDigest);
    }

    async Task ShowDigest()
    {
        DigestRows.Children.Clear();
        if (DigestDay.SelectedItem is not string day)
        {
            DigestStatus.Text = Strings.Get("DigestNone");
            return;
        }
        var id = accountId;
        var digest = await host.Read(core => core.Digest(id, day));
        if (digest is null)
        {
            DigestStatus.Text = Strings.Get("DigestNone");
            return;
        }
        DigestStatus.Text = string.Format(Strings.Get("DigestOf"), digest.Day, Count("Newsletters", digest.Entries.Length + digest.Omitted));
        foreach (var entry in digest.Entries)
        {
            var e = entry;
            var panel = new StackPanel { Spacing = 2 };
            panel.Children.Add(Text(string.Format(Strings.Get("DigestEntry"), e.Sender, e.Subject), "AlazyHeading"));
            panel.Children.Add(Text(e.Summary ?? Strings.Get("DigestNoSummary"), "AlazyBodySecondary"));
            panel.Children.Add(Row(
                Small(Strings.Get("UnsubscribeButton"), string.Format(Strings.Get("UnsubscribeName"), e.Sender), () => Run(() => Unsubscribe(e)), "DigestUnsubscribe"),
                Small(Strings.Get("ArchiveEntry"), string.Format(Strings.Get("ArchiveEntryName"), e.Sender), () => Run(() => ArchiveFrom(AddressOf(e.Sender))), "DigestArchive")));
            DigestRows.Children.Add(panel);
        }
        if (digest.Omitted > 0)
            DigestRows.Children.Add(Text(string.Format(Strings.Get("AndMore"), digest.Omitted)));
    }

    // The sender of a newsletter is shown as "Name <address>" or just the address.
    static string AddressOf(string sender)
    {
        var inside = Regex.Match(sender, "<([^>]+)>");
        return (inside.Success ? inside.Groups[1].Value : sender).Trim();
    }

    async Task Unsubscribe(DigestEntryInfo entry)
    {
        var id = accountId;
        var offer = await host.Read(core => core.UnsubscribeOffer(id, entry.MessageId));
        if (offer is null || offer.Methods.Length == 0)
        {
            Status.Text = string.Format(Strings.Get("UnsubscribeNone"), entry.Sender);
            return;
        }
        // The first way is the one to try first.
        var how = offer.Methods[0] switch
        {
            UnsubscribeMethod.OneClick o => string.Format(Strings.Get("UnsubscribeOneClick"), HostOf(o.Url)),
            UnsubscribeMethod.Mailto m => string.Format(Strings.Get("UnsubscribeMailto"), m.To),
            UnsubscribeMethod.Link l => string.Format(Strings.Get("UnsubscribeLink"), HostOf(l.Url)),
            _ => "",
        };
        if (!await Confirm(XamlRoot, string.Format(Strings.Get("UnsubscribeTitle"), offer.Sender), how, Strings.Get("UnsubscribeButton"))) return;
        var done = await host.Write(id, core => core.UnsubscribePerform(id, entry.MessageId, 0));
        switch (done)
        {
            case UnsubscribeDone.Posted:
                Status.Text = string.Format(Strings.Get("UnsubscribePosted"), offer.Sender);
                break;
            case UnsubscribeDone.Queued:
                Status.Text = string.Format(Strings.Get("UnsubscribeQueued"), offer.Sender);
                break;
            case UnsubscribeDone.Open open:
                if (LinkPolicy.Decide(open.Url) is { Kind: LinkKind.Web, Uri: { } uri }) await LinkPrompt.AskAndOpen(XamlRoot, uri);
                break;
        }
    }

    static string HostOf(string url) => Uri.TryCreate(url, UriKind.Absolute, out var uri) ? uri.IdnHost : url;

    // Building yesterday's digest sends newsletter text to the digest engine. Hosted AI is explained
    // once per account, apart from Organize's notice since the mail differs, and an own cloud key
    // every time (promise 4); a local engine needs no notice.
    void OnDigestBuild(object sender, RoutedEventArgs e) => _ = Run(async () =>
    {
        var id = accountId;
        var address = accounts.First(a => a.Id == id).Address;
        var tasks = await host.Read(core => core.AiTaskEngines());
        var engineId = tasks.FirstOrDefault(t => t.Task == "digest")?.EngineId ?? "hosted";
        var engine = (await host.Read(core => core.AiEngines())).FirstOrDefault(x => x.Id == engineId);
        var kind = engine?.Class ?? AiEngineClass.Hosted;
        // Yesterday is over, so its digest has every newsletter; pressing again adds any that came later.
        var yesterday = DateTime.Today.AddDays(-1);
        var start = new DateTimeOffset(yesterday).ToUnixTimeSeconds();
        var end = new DateTimeOffset(yesterday.AddDays(1)).ToUnixTimeSeconds();
        var day = yesterday.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
        var seenKey = EngineNotice.DigestSeenKey(kind, address);
        // What the person was told it could cost; the build leaves out newsletters that came after it.
        DigestEstimate? shown = null;
        if (EngineNotice.Needed(kind, seenKey is not null && settings.Get(seenKey, false)) == NoticeStep.Ask)
        {
            var recipient = kind == AiEngineClass.Hosted || engine is null ? Strings.Get("RecipientHostedModel") : engine.Label;
            var body = string.Format(Strings.Get("DigestNoticeBody"), recipient, address);
            var sends = true;
            if (kind == AiEngineClass.Cloud)
            {
                // An own key is paid by the person, so the most it can cost comes with the notice.
                shown = await host.Read(core => core.DigestEstimate(id, day, start, end));
                var estimate = shown.Estimate;
                var cost = EngineNotice.Cost(estimate.MaxCostUsd);
                body += " " + (cost is null ? Strings.Get("CostUnknown") : string.Format(Strings.Get("CostUpTo"), cost));
                // An account that does not allow the engine sends nothing, so there is nothing to ask.
                sends = estimate.ItemsSent > 0;
            }
            if (sends)
            {
                if (!await Confirm(XamlRoot, Strings.Get("DigestNoticeTitle"), body, Strings.Get("DigestNoticeStart"))) return;
                if (seenKey is not null) settings.Set(seenKey, true);
            }
        }
        var result = await host.Write(id, core => core.DigestBuild(id, day, start, end, shown?.Through));
        await RefreshDigestDays();
        // A new digest is shown by the refresh; the other answers say why there is none.
        var why = result switch
        {
            DigestResult.NotMainComputer => "DigestNotMain",
            DigestResult.OnBattery => "DigestOnBattery",
            DigestResult.Exists => "DigestExists",
            _ => null,
        };
        if (why is not null) DigestStatus.Text = Strings.Get(why);
    });
}
