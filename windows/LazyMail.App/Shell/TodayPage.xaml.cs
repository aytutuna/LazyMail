using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using uniffi.lazymail_core;
using Windows.Globalization.DateTimeFormatting;

namespace LazyMail;

public sealed partial class TodayPage : Page
{
    // Conversations the inbox card lists.
    const int NewestShown = 5;

    readonly OneShotTimer refresh = new();
    CoreHost host = null!;
    PageArgs args = null!;

    public TodayPage()
    {
        InitializeComponent();
        var now = DateTime.Now;
        Greeting.Text = Strings.Get(now.Hour switch { >= 5 and < 12 => "GreetingMorning", >= 12 and < 18 => "GreetingAfternoon", _ => "GreetingEvening" });
        Date.Text = new DateTimeFormatter("dayofweek month day", [Strings.Get("DateLanguage")]).Format(now);
    }

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        args = (PageArgs)e.Parameter;
        host = args.Host;
        host.Event += OnEvent;
        host.ModelFetch.Changed += OnModelFetch;
        ShowSetup();
        await Fill();
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        host.Event -= OnEvent;
        host.ModelFetch.Changed -= OnModelFetch;
        refresh.Stop();
    }

    async void OnModelFetch()
    {
        // Only the Organize step shows the download; the other steps keep what the person has on screen.
        if (args.Window.FirstRun.Step == FirstRunStep.Organize) ShowSetup();
        await Fill();
    }

    void OnEvent(CoreEvent e)
    {
        if (e is CoreEvent.FolderSynced or CoreEvent.RuleNotice or CoreEvent.NeedsSignIn or CoreEvent.AiSignedOut or CoreEvent.AiAllowance or CoreEvent.OrganizeProgress or CoreEvent.JoinRequested or CoreEvent.SettingsChanged or CoreEvent.AiDownload)
            refresh.Start(TimeSpan.FromMilliseconds(400), async () => await Fill());
    }

    // The steps of the first run that come after the account: backup, tray, crash reports and Organize.
    void ShowSetup()
    {
        var window = args.Window;
        if (!window.FirstRun.Active || window.FirstRun.FillsPage)
        {
            Setup.Visibility = Visibility.Collapsed;
            Setup.Child = null;
            return;
        }
        Setup.Child = new FirstRunSection(window.NewSettingsContext(), window.NewFirstRunContext(ShowSetup));
        Setup.Visibility = Visibility.Visible;
    }

    async Task Fill()
    {
        try
        {
            var accounts = await host.Read(c => c.Accounts());
            var (unread, newest) = await host.Read(c => Inbox(c, accounts));
            var proposals = await host.Read(c => Proposals(c, accounts));
            AiAllowance? allowance = null;
            try
            {
                allowance = await host.Read(c => c.AiHostedAllowance());
            }
            catch (CoreException)
            {
            }

            var joins = Array.Empty<JoinRequest>();
            try
            {
                joins = await host.Read(c => c.KnownJoinRequests());
            }
            catch (CoreException)
            {
            }

            var model = await FirstRunModel.State(host, args.Window.FirstRun);
            var state = host.State;
            var facts = new TodayFacts(accounts.Length, proposals, state.RuleNotices.Count, state.NeedsSignIn.Count, state.AiSignedOut, allowance is not null, joins.Length, model);
            var left = new List<UIElement>();
            var right = new List<UIElement>();
            foreach (var card in TodayCards.Show(facts))
            {
                switch (card)
                {
                    case TodayCard.Inbox:
                        left.Add(InboxCard(unread, newest));
                        break;
                    case TodayCard.Proposals:
                        right.Add(Card("TodayProposals", "TodayProposalsTitle", Body(string.Format(Strings.Get("TodayProposalsBody"), proposals)), Act("TodayReview", args.Window.OpenOrganize)));
                        break;
                    case TodayCard.RuleNotices:
                        right.Add(RuleCard());
                        break;
                    case TodayCard.SignIn:
                        right.Add(SignInCard(accounts));
                        break;
                    case TodayCard.JoinRequests:
                        right.Add(Card("TodayJoin", "TodayJoinTitle", Line(string.Format(Strings.Get("TodayJoinBody"), string.Join(", ", joins.Select(j => j.Name)))), Act("TodayOpenDevices", () => args.Window.OpenSettings("Devices"), primary: true)));
                        break;
                    case TodayCard.Ai:
                        right.Add(AiCard(allowance));
                        break;
                    case TodayCard.Model:
                        right.Add(ModelCard(model));
                        break;
                }
            }
            Place(left, right);
        }
        catch (CoreException)
        {
            // The cards stay as they were; the next event draws them again.
        }
    }

    static (uint Unread, AccountThread[] Newest) Inbox(Core core, AccountInfo[] accounts)
    {
        uint unread = 0;
        foreach (var account in accounts)
            if (core.RoleView(account.Id, "inbox") is { } view) unread += core.ViewUnread(account.Id, view);
        return (unread, core.AllThreads("inbox", 0, NewestShown));
    }

    static int Proposals(Core core, AccountInfo[] accounts)
    {
        var count = 0;
        foreach (var account in accounts)
        {
            try
            {
                count += core.OrganizeProposals(account.Id).Length;
            }
            catch (CoreException)
            {
            }
        }
        return count;
    }

    // The inbox card takes the wide column; with nothing beside it, it takes both.
    void Place(List<UIElement> left, List<UIElement> right)
    {
        Cards.Children.Clear();
        var beside = right.Count > 0;
        foreach (var card in left)
        {
            Grid.SetColumnSpan((FrameworkElement)card, beside ? 1 : 2);
            Cards.Children.Add(card);
        }
        if (!beside) return;
        var stack = new StackPanel { Spacing = 12 };
        foreach (var card in right) stack.Children.Add(card);
        Grid.SetColumn(stack, left.Count > 0 ? 1 : 0);
        Grid.SetColumnSpan(stack, left.Count > 0 ? 1 : 2);
        Cards.Children.Add(stack);
    }

    UIElement InboxCard(uint unread, AccountThread[] newest)
    {
        var rows = new StackPanel { Spacing = 8 };
        rows.Children.Add(Body(unread > 0 ? string.Format(Strings.Get("TodayInboxUnread"), unread) : Strings.Get("TodayInboxNone")));
        foreach (var thread in newest)
        {
            var row = MailRow.Of(thread.AccountId, thread.Thread);
            rows.Children.Add(Line($"{row.Sender}  {row.Subject}  {InboxPage.TimeOf(row.Date)}", row.Unread > 0 ? "AlazyBody" : "AlazyBodySecondary"));
        }
        rows.Children.Add(Act("TodayOpenInbox", args.Window.OpenInbox, primary: true));
        return Card("TodayInbox", "TodayInboxTitle", rows);
    }

    UIElement RuleCard()
    {
        var rows = new StackPanel { Spacing = 6 };
        foreach (var notice in host.State.RuleNotices.Take(NewestShown))
            rows.Children.Add(Line(string.Format(Strings.Get("TodayRuleLine"), notice.RuleName, notice.From, notice.Subject)));
        rows.Children.Add(Buttons(
            Act("TodayOpenInbox", args.Window.OpenInbox),
            Act("TodayDismiss", () =>
            {
                host.State.ClearRuleNotices();
                _ = Fill();
            })));
        return Card("TodayRules", "TodayRulesTitle", rows);
    }

    UIElement SignInCard(AccountInfo[] accounts)
    {
        var rows = new StackPanel { Spacing = 6 };
        foreach (var (id, reason) in host.State.NeedsSignIn)
        {
            var address = accounts.FirstOrDefault(a => a.Id == id)?.Address ?? id;
            rows.Children.Add(Body(string.Format(Strings.Get("TodaySignInLine"), address, reason)));
        }
        rows.Children.Add(Act("TodayOpenSettings", () => args.Window.OpenSettings("Accounts")));
        return Card("TodaySignIn", "TodaySignInTitle", rows);
    }

    UIElement AiCard(AiAllowance? allowance)
    {
        switch (TodayCards.Ai(host.State.AiSignedOut, allowance is not null, allowance?.RemainingMicrousd))
        {
            case AiCardLine.SignedOut:
                return Card("TodayAi", "TodayAiTitle", Body(Strings.Get("AlazySignedOut")), Act("TodayOpenSettings", () => args.Window.OpenSettings("Accounts")));
            case AiCardLine.UsedUp:
                return Card("TodayAi", "TodayAiTitle", Body(Strings.Get("ProblemAllowanceUsed")), Act("TodayOpenAiSettings", () => args.Window.OpenSettings("Ai")));
            default:
                return Card("TodayAi", "TodayAiTitle", Body(AiLine(allowance!)));
        }
    }

    UIElement ModelCard(ModelFetchState model)
    {
        if (model == ModelFetchState.Running) return Card("TodayModel", "TodayModelTitle", Body(Strings.Get("TodayModelRunning")));
        return Card("TodayModel", "TodayModelTitle", Body(string.Format(Strings.Get("TodayModelFailed"), FirstRunModel.Failure(host))), Act("TodayOpenAiSettings", () => args.Window.OpenSettings("Ai")));
    }

    static string AiLine(AiAllowance allowance)
    {
        if (allowance.RemainingMicrousd is not { } left) return Strings.Get("AlazyPlan");
        var amount = $"{left / 1_000_000.0:F2}";
        return allowance.ResetsAt is { } at
            ? string.Format(Strings.Get("AlazyAllowanceLeft"), amount, DateTimeOffset.FromUnixTimeSeconds((long)at).LocalDateTime.ToString("d"))
            : string.Format(Strings.Get("AiAllowanceLeft"), amount);
    }

    // A line that keeps its marks inside its own box (decision of 2026-12-03).
    static ClipGrid Line(string text, string style = "AlazyBody")
    {
        var line = new ClipGrid();
        line.Children.Add(new TextBlock { Text = text, Style = (Style)Application.Current.Resources[style], TextTrimming = TextTrimming.CharacterEllipsis });
        return line;
    }

    static TextBlock Body(string text) => new() { Text = text, Style = (Style)Application.Current.Resources["AlazyBody"], TextWrapping = TextWrapping.Wrap };

    static StackPanel Buttons(params UIElement[] buttons)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var button in buttons) row.Children.Add(button);
        return row;
    }

    static Button Act(string key, Action click, bool primary = false)
    {
        var button = new Button
        {
            Content = Strings.Get(key),
            Style = (Style)Application.Current.Resources[primary ? "AlazyPrimaryButton" : "AlazyQuietButton"],
        };
        AutomationProperties.SetName(button, Strings.Get(key));
        button.Click += (_, _) => click();
        return button;
    }

    static Border Card(string id, string titleKey, params UIElement[] content)
    {
        var heading = new TextBlock { Text = Strings.Get(titleKey), Style = (Style)Application.Current.Resources["AlazyHeading"] };
        AutomationProperties.SetHeadingLevel(heading, AutomationHeadingLevel.Level2);
        var inside = new StackPanel { Spacing = 8, Children = { heading } };
        foreach (var item in content) inside.Children.Add(item);
        var card = new Border
        {
            Style = (Style)Application.Current.Resources["AlazyCard"],
            Padding = (Thickness)Application.Current.Resources["AlazyCardPadding"],
            Child = inside,
        };
        AutomationProperties.SetAutomationId(heading, id);
        return card;
    }
}
