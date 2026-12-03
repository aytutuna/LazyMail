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
