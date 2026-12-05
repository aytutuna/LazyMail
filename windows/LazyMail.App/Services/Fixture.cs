#if FIXTURE
using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// Test builds only, made with the fixture core: a demo account with generated mail and a scripted
// engine for Organize, picked by --fixture local or --fixture cloud, and a small window with
// the controls a UI test needs to make mail arrive. `--seed N` sets how many messages the account
// starts with (60 by default); `--perf FILE` times the list and the open path on it and writes
// the numbers to FILE.
static class Fixture
{
    public static async Task<string> Prepare(CoreHost host)
    {
        var args = Environment.GetCommandLineArgs();
        var kind = Text(args, "--fixture") ?? "local";
        var count = Number(args, "--seed") ?? 60;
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
        var seeding = Stopwatch.StartNew();
        await host.Read(core =>
        {
            core.SeedDemoMailbox(id, (uint)count);
            core.AiSetTaskEngine("organize", kind == "cloud" ? "fixture-cloud" : "fixture-local");
            return 0;
        });
        seeding.Stop();
        if (Text(args, "--perf") is { } file) await Measure(host, id, count, seeding.Elapsed, file);
        return id;
    }

    static int? Number(string[] args, string name) => Text(args, name) is { } t && int.TryParse(t, out var n) ? n : null;

    static string? Text(string[] args, string name)
    {
        var at = Array.IndexOf(args, name);
        return at >= 0 && at + 1 < args.Length ? args[at + 1] : null;
    }

    // The first page of the list, a deeper page, and the path of opening a conversation, each
    // timed from the call to its answer, as the screens make them.
    static async Task Measure(CoreHost host, string account, int count, TimeSpan seeding, string file)
    {
        var lines = new List<string> { $"messages {count}", $"seeding {seeding.TotalMilliseconds:0} ms" };
        async Task<T> Time<T>(string what, Func<Core, T> call)
        {
            var clock = Stopwatch.StartNew();
            var result = await host.Read(call);
            lines.Add($"{what} {clock.Elapsed.TotalMilliseconds:0} ms");
            return result;
        }
        var first = await Time("first page of conversations", c => c.AllThreads("inbox", 0, 50));
        await Time("page at 1000", c => c.AllThreads("inbox", 1000, 50));
        await Time("first page of messages", c => c.Messages(account, c.RoleView(account, "inbox")!, 0, 50));
        await Time("search", c => c.Search(account, new SearchRequest(Text: "update", From: null, To: null, Subject: null, FolderId: null, Label: null, After: null, Before: null, HasAttachment: false, Unread: false, Flagged: false, Limit: 50, Offset: 0)));
        var newest = first[0].Thread;
        var messages = await Time("conversation messages", c => c.ThreadMessages(account, newest.ThreadId));
        // What the page runs when a row is chosen: the view of the role, the conversation, then
        // the open message and its cleaned HTML.
        await Time("open a conversation as the page does", c =>
        {
            if (c.RoleView(account, "inbox") is null) return 0;
            var thread = c.ThreadMessages(account, newest.ThreadId);
            c.Message(account, thread[^1].Id);
            c.MessageHtml(account, thread[^1].Id, false, false);
            return thread.Length;
        });
        await Time("one message", c => c.Message(account, messages[^1].Id));
        await Time("cleaned HTML of one message", c => c.MessageHtml(account, messages[^1].Id, false, false));
        await Time("views", c => c.Views(account));
        var trashed = await Time("first page of Trash conversations", c => c.AllThreads("trash", 0, 50));
        if (trashed.Length > 0)
        {
            var inTrash = trashed[0].Thread;
            await Time("open a Trash conversation", c => c.RoleView(account, "trash") is { } trash ? c.ViewThreadMessages(account, trash, inTrash.ThreadId) : []);
        }
        File.WriteAllLines(file, lines);
    }

    static Button Tool(string text, string id, Func<Task> run)
    {
        var button = new Button { Content = text };
        AutomationProperties.SetAutomationId(button, id);
        button.Click += async (_, _) => await run();
        return button;
    }

    public static void ShowTools(CoreHost host, string accountId)
    {
        if (Text(Environment.GetCommandLineArgs(), "--fixture") is null) return;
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
                return core.Messages(accountId, new uniffi.lazymail_core.MailView.Inbox(), 0, 5000).Length;
            });
            inbox.Text = $"Inbox: {n}";
        };
        // Raise what a real sync would, for the banner and the download status.
        var signIn = Tool("Needs sign in", "FixtureNeedsSignIn", () => host.Read(core => core.EmitDemoEvent(new CoreEvent.NeedsSignIn(accountId, "The password was refused."))));
        var downloading = Tool("Start download", "FixtureDownload", () => host.Read(core =>
        {
            core.EmitDemoEvent(new CoreEvent.Progress(accountId, "INBOX", SyncPhase.Headers, 1200, 4000, 35, 120));
            core.EmitDemoEvent(new CoreEvent.Progress(accountId, "Sent", SyncPhase.Headers, 3, 9, 0.5, null));
        }));
        var downloaded = Tool("Finish download", "FixtureDownloaded", () => host.Read(core =>
        {
            foreach (var folder in new[] { "INBOX", "Sent" })
                core.EmitDemoEvent(new CoreEvent.FolderSynced(accountId, folder, new SyncSummary(0, 0, 0)));
        }));
        // Mail reaches the Trash while the Empty Trash question is open.
        // The button says when the mail is in, so a test knows the count it will be asked about.
        var trash = new Button { Content = "Grow the Trash" };
        AutomationProperties.SetAutomationId(trash, "FixtureGrowTrash");
        trash.Click += async (_, _) =>
        {
            await host.Read(core => core.GrowDemoTrash(accountId, 2));
            trash.Content = "Trash grown";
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
        new Window { Title = "Fixture tools", Content = new StackPanel { Children = { seed, count, inbox, signIn, downloading, downloaded, trash, move, label, countRules, ruleRows } } }.Activate();
    }
}
#endif
