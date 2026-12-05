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

    sealed class PlainKey : WrappingKey
    {
        public byte[] Wrap(byte[] aad, byte[] plain) => plain;

        public byte[] Unwrap(byte[] aad, byte[] wrapped) => wrapped;
    }

    sealed class NoTokens : TokenProvider
    {
        public string AccessToken(string accountId, string address, TokenResource resource) => throw new TokenFailure.InteractionRequired();
    }

    // Held for the run: the second device reads its settings folder.
    public static Core? FirstDevice { get; private set; }

    // Makes `core` a second device of a demo mailbox whose settings already have a key, and starts its setup:
    // the core answers that the device has to join.
    public static AccountOutcome NoKeyOutcome(Core core, string accountId)
    {
        var dir = Path.Combine(AppData.Root, "fixture-first-device");
        if (Directory.Exists(dir)) Directory.Delete(dir, true);
        Directory.CreateDirectory(dir);
        var first = new Core(dir, "First PC", new PlainKey(), new NoTokens());
        var firstId = first.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false)).Account.Id;
        first.SeedDemoMailbox(firstId, 5);
        FirstDevice = first;
        core.JoinDemoSettingsOf(accountId, first);
        return AccountOutcome.Of(core.SetupSettings());
    }

    // With ALAZY_FIXTURE_NOTICES set, the Devices page also lists a device and a request that draw its warnings,
    // since no demo state reaches them.
    static bool Notices => !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("ALAZY_FIXTURE_NOTICES"));

    public static DeviceInfo[] WithNoticeDevices(DeviceInfo[] devices) => !Notices ? devices :
    [
        .. devices,
        new DeviceInfo("fixture-lookalike", "Kitchen laptop", false, false, null, null, 0, true, true),
        new DeviceInfo("fixture-norecord", "Old tablet", false, false, null, null, 0, false, false),
    ];

    public static JoinRequest[] WithNoticeRequests(JoinRequest[] requests) => !Notices ? requests :
    [
        .. requests,
        new JoinRequest("fixture-n1", "fixture-d1", "Garage PC", true, false),
        new JoinRequest("fixture-n2", "fixture-d2", "Lost phone", false, true),
    ];
}
#endif
