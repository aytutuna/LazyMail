using uniffi.lazymail_core;

namespace LazyMail.FixtureTests;

public class DevicesTests : IDisposable
{
    // The core wraps its secrets with this; the shell's real key needs the Windows vault.
    sealed class PlainKey : WrappingKey
    {
        public byte[] Wrap(byte[] aad, byte[] plain) => plain;

        public byte[] Unwrap(byte[] aad, byte[] wrapped) => wrapped;
    }

    sealed class NoTokens : TokenProvider
    {
        public string AccessToken(string accountId, string address, TokenResource resource) => throw new TokenFailure.InteractionRequired();
    }

    readonly string dir = Path.Combine(Path.GetTempPath(), "alazy-fixture-" + Guid.NewGuid());
    readonly Core core;

    public DevicesTests()
    {
        Directory.CreateDirectory(dir);
        core = new Core(dir, "Test PC", new PlainKey(), new NoTokens());
    }

    public void Dispose()
    {
        core.Dispose();
        Directory.Delete(dir, true);
    }

    string AddLocalAccount() => core.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false)).Account.Id;

    string Ready()
    {
        var id = AddLocalAccount();
        core.SeedDemoMailbox(id, 5);
        return id;
    }

    [Fact]
    public void WithOnlyALocalAccountThereIsNoSyncAccountAndNothingToOffer()
    {
        AddLocalAccount();
        var state = core.SettingsState();
        Assert.Equal(SettingsState.NoSyncAccount, state);
        var view = DevicesView.For(state);
        Assert.Equal("DevicesNoSyncAccount", view.Message);
        Assert.False(view.ListsDevices || view.CanSetUp || view.CanJoin || view.CanRecover || view.CanStartNewKey || view.CanChangeDevices);
    }

    [Fact]
    public void ADemoAccountWithItsSettingsFolderIsReadyAndOffersTheDeviceControls()
    {
        Ready();
        var state = core.SettingsState();
        Assert.Equal(SettingsState.Ready, state);
        var view = DevicesView.For(state);
        Assert.Equal("DevicesReady", view.Message);
        Assert.True(view.ListsDevices && view.CanChangeDevices);
        Assert.False(view.CanSetUp || view.CanJoin || view.CanRecover || view.CanStartNewKey);

        var devices = core.Devices();
        var self = Assert.Single(devices);
        Assert.True(self.IsThisDevice);
        Assert.Equal("Test PC", self.Name);
        Assert.Empty(core.JoinRequests());
    }

    [Fact]
    public void AValueAlreadyInTheFolderIsNotReplacedByTheNewAccountsDefault()
    {
        Ready();
        var key = SyncedKeys.NotifyAccount("home@demo.test");
        core.SetSetting(key, Notify.All);
        var synced = core.Settings().ToDictionary(e => e.Key, e => e.Value);
        Assert.Empty(Notify.Unset(synced, new Dictionary<string, string> { [key] = Notify.None }));
    }

    [Fact]
    public void SettingsSavedThroughTheShellsKeysComeBack()
    {
        Ready();
        var key = SyncedKeys.NotifyAccount("Me@Demo.test");
        core.SetSetting(key, "none");
        core.SetSetting(SyncedKeys.Conversations, SettingValue.Text(false));
        var all = core.Settings().ToDictionary(e => e.Key, e => e.Value);
        Assert.Equal("none", all[key]);
        Assert.False(SettingValue.Bool(all[SyncedKeys.Conversations], true));
        Assert.True(SyncedKeys.IsSynced(key));
    }

    [Fact]
    public void TheMainComputerCanBeChosenAndCleared()
    {
        Ready();
        var self = core.Devices().Single().Id;
        core.SetMainComputer(self);
        Assert.Equal(self, core.MainComputer());
        Assert.True(core.Devices().Single().IsMainComputer);
        core.SetMainComputer(null);
        Assert.Null(core.MainComputer());
    }

    [Fact]
    public void ANewRecoveryCodeKeepsTheDevicesTheShellListsAndTheStateReady()
    {
        Ready();
        var self = core.Devices().Single();
        var code = core.ReissueRecovery(DevicesKeep(core.Devices()));
        Assert.False(string.IsNullOrWhiteSpace(code));
        Assert.Equal(SettingsState.Ready, core.SettingsState());
        Assert.Equal(self.Id, core.Devices().Single().Id);
    }

    [Fact]
    public void ADeviceThatHasTheKeyIsNotOfferedANewOne()
    {
        Ready();
        Assert.ThrowsAny<CoreException>(() => core.StartNewKey());
    }

    // Each of these needs a second device in real use, so the fixture core reports them on request.
    [Fact]
    public void TheKeyStatesTheFixtureForcesShowTheirOwnMessage()
    {
        Ready();
        (SettingsState State, string Message)[] forced =
        [
            (SettingsState.NoKey, "DevicesNoKey"),
            (SettingsState.NeedsRejoin, "DevicesNeedsRejoin"),
            (SettingsState.KeyConflict, "DevicesKeyConflict"),
        ];
        foreach (var (want, message) in forced)
        {
            core.SetDemoSettingsState(want);
            var state = core.SettingsState();
            Assert.Equal(want, state);
            Assert.Equal(message, DevicesView.For(state).Message);
        }
        core.SetDemoSettingsState(null);
        Assert.Equal(SettingsState.Ready, core.SettingsState());
    }

    // The same rule as the Devices section: every device with a record stays.
    static string[] DevicesKeep(DeviceInfo[] all) => all.Where(d => d.HasRecord).Select(d => d.Id).ToArray();
}
