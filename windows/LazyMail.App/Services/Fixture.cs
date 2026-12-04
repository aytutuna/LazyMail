#if FIXTURE
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// Test builds only, made with the fixture core: a demo account with generated mail and a scripted
// engine for Organize, picked by --fixture local or --fixture cloud, and a small window with
// the controls a UI test needs to make mail arrive.
static class Fixture
{
    public static async Task<string> Prepare(CoreHost host)
    {
        var args = Environment.GetCommandLineArgs();
        var at = Array.IndexOf(args, "--fixture");
        var kind = at >= 0 && at + 1 < args.Length ? args[at + 1] : "local";
        var accounts = await host.Read(core => core.Accounts());
        if (accounts.Length > 0) return accounts[0].Id;
        var id = (await host.Read(core => core.AddAccount(new AccountSetup(
            Address: "me@demo.test",
            Name: "Me",
            Provider: ProviderKind.Local,
            Password: null,
            Server: null,
            PinnedCertificate: null,
            UseGraph: false)))).Account.Id;
        await host.Read(core =>
        {
            core.SeedDemoMailbox(id, 60);
            core.AiSetTaskEngine("organize", kind == "cloud" ? "fixture-cloud" : "fixture-local");
            return 0;
        });
        return id;
    }

    public static void ShowTools(CoreHost host, string accountId)
    {
        // Seeding reports a synced Inbox through the core, as a real sync does.
        var seed = new Button { Content = "Seed more mail" };
        AutomationProperties.SetAutomationId(seed, "FixtureSeedMore");
        seed.Click += async (_, _) => await host.Read(core => core.SeedDemoMailbox(accountId, 8));
        var inbox = new TextBlock { Text = "Inbox: ?" };
        AutomationProperties.SetAutomationId(inbox, "FixtureInboxCount");
        var count = new Button { Content = "Count the Inbox" };
        AutomationProperties.SetAutomationId(count, "FixtureCountInbox");
        count.Click += async (_, _) =>
        {
            inbox.Text = "Inbox: ?";
            var n = await host.Read(core =>
            {
                var folder = core.Folders(accountId).First(f => f.Role == "inbox");
                return core.Messages(accountId, new uniffi.lazymail_core.MailView.Folder(folder.Id), 0, 5000).Length;
            });
            inbox.Text = $"Inbox: {n}";
        };
        // Things the person does from the inbox, which this build has no page for yet.
        var move = new Button { Content = "Move one message" };
        AutomationProperties.SetAutomationId(move, "FixtureMoveOne");
        move.Click += async (_, _) => await host.Read(core =>
        {
            var folders = core.Folders(accountId);
            var from = folders.First(f => f.Role == "inbox");
            var to = folders.First(f => f.Role == "archive");
            var first = core.Messages(accountId, new uniffi.lazymail_core.MailView.Folder(from.Id), 0, 1)[0];
            core.MoveMessage(accountId, first.Id, to.Id);
        });
        var label = new Button { Content = "Label one message" };
        AutomationProperties.SetAutomationId(label, "FixtureLabelOne");
        label.Click += async (_, _) => await host.Read(core =>
        {
            var from = core.Folders(accountId).First(f => f.Role == "inbox");
            var first = core.Messages(accountId, new uniffi.lazymail_core.MailView.Folder(from.Id), 0, 1)[0];
            core.EditLabel(accountId, first.Id, "Trips", true);
        });
        var ruleRows = new TextBlock { Text = "Rule rows: ?" };
        AutomationProperties.SetAutomationId(ruleRows, "FixtureRuleRows");
        var countRules = new Button { Content = "Count the rule rows" };
        AutomationProperties.SetAutomationId(countRules, "FixtureCountRuleRows");
        countRules.Click += async (_, _) =>
        {
            ruleRows.Text = "Rule rows: ?";
            var n = await host.Read(core => core.RulesUndoRows(accountId).Length);
            ruleRows.Text = $"Rule rows: {n}";
        };
        new Window { Title = "Fixture tools", Content = new StackPanel { Children = { seed, count, inbox, move, label, countRules, ruleRows } } }.Activate();
    }
}
#endif
