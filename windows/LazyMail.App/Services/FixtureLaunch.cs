#if FIXTURE
using uniffi.lazymail_core;

namespace LazyMail;

// Only in the app built against the fixture core for windows/devices.ps1. ALAZY_FIXTURE_SETTINGS_STATE
// (NoKey, NeedsRejoin, KeyConflict or Ready) starts the app on a demo account that reports that state.
static class FixtureLaunch
{
    public static void Apply(Core core)
    {
        var wanted = Environment.GetEnvironmentVariable("ALAZY_FIXTURE_SETTINGS_STATE");
        if (string.IsNullOrEmpty(wanted)) return;
        var id = core.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false)).Account.Id;
        core.SeedDemoMailbox(id, 5);
        core.SetDemoSettingsState(Enum.Parse<SettingsState>(wanted));
    }
}
#endif
