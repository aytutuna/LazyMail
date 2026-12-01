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

    public static void ShowTools(CoreHost host, AutomationRunner runner, string accountId)
    {
        var seed = new Button { Content = "Seed more mail" };
        AutomationProperties.SetAutomationId(seed, "FixtureSeedMore");
        seed.Click += async (_, _) =>
        {
            await host.Read(core => core.SeedDemoMailbox(accountId, 8));
            await runner.Scheduler.MailArrived(accountId);
        };
        new Window { Title = "Fixture tools", Content = new StackPanel { Children = { seed } } }.Activate();
    }
}
#endif
