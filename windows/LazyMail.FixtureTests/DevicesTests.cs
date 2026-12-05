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
    readonly List<(Core Core, string Dir)> others = [];

    public DevicesTests()
    {
        Directory.CreateDirectory(dir);
        core = new Core(dir, "Test PC", new PlainKey(), new NoTokens());
    }

    public void Dispose()
    {
        core.Dispose();
        Directory.Delete(dir, true);
        foreach (var (other, otherDir) in others)
        {
            other.Dispose();
            Directory.Delete(otherDir, true);
        }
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
    public void TheSwitchOnHoverImagesIsWhatTheViewAndThePrivacySectionRead()
    {
        Ready();
        Assert.False(core.BlockLazyImagesOn());
        core.SetBlockLazyImages(true);
        // MessageItem passes this value on as the view's strict flag, and the Privacy section shows the synced one.
        Assert.True(core.BlockLazyImagesOn());
        var all = core.Settings().ToDictionary(e => e.Key, e => e.Value);
        Assert.True(MailPrefs.BlockLazyImages(all));
        core.SetBlockLazyImages(false);
        Assert.False(core.BlockLazyImagesOn());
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

    // A second device on the first one's settings folder: it has no key until it joins or recovers.
    Core SecondDevice()
    {
        var otherDir = Path.Combine(Path.GetTempPath(), "alazy-fixture-" + Guid.NewGuid());
        Directory.CreateDirectory(otherDir);
        var other = new Core(otherDir, "Second PC", new PlainKey(), new NoTokens());
        others.Add((other, otherDir));
        var id = other.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false)).Account.Id;
        other.JoinDemoSettingsOf(id, core);
        Assert.Equal(SettingsState.NoKey, other.SettingsState());
        return other;
    }

    // The steps a person takes on both screens, with the 4-digit code read out and typed.
    void LetIn(Core guest)
    {
        guest.RequestJoin();
        var request = core.JoinRequests().Single(r => r.Name == "Second PC");
        core.OfferJoin(request.Nonce);
        var offer = guest.JoinOffers().Single();
        var shown = core.JoinCode(request.Nonce)!;
        core.ApproveJoin(request.Nonce, offer.Code);
        guest.FinishJoin(offer.DeviceId, shown);
    }

    // CoreHost holds one JoinProgress for the whole run, so an offer made before the Settings window
    // closed is still waited for when it opens again and the new device has answered by then.
    [Fact]
    public async Task AnOfferWaitsForTheNewDevicesAnswerAcrossAClosedWindow()
    {
        Ready();
        var second = SecondDevice();
        var join = new JoinProgress(
            nonce => Task.Run(() => core.OfferJoin(nonce)),
            nonce => Task.Run(() => core.JoinCode(nonce)),
            async () => (await Task.Run(() => core.JoinRequests())).Select(r => r.Nonce));

        second.RequestJoin();
        var request = core.JoinRequests().Single();
        await join.Allow(request.Nonce);
        Assert.Empty(await join.Answered());
        Assert.True(join.Waiting(request.Nonce));

        // The window is closed here; the new device answers meanwhile.
        var offer = second.JoinOffers().Single();
        var answered = Assert.Single(await join.Answered());
        Assert.Equal(request.Nonce, answered.Nonce);
        Assert.Equal(offer.Code, answered.Code);
    }

    // The first device removes the second, which finds out on its next pull. Returns the new recovery code.
    (Core Second, string Code) RemovedSecond()
    {
        Ready();
        var second = SecondDevice();
        LetIn(second);
        Assert.Equal(SettingsState.Ready, second.SettingsState());
        var devices = core.Devices();
        var gone = devices.Single(d => d.Name == "Second PC");
        var code = core.RemoveDevice(gone.Id, DevicesKeep(devices).Where(i => i != gone.Id).ToArray());
        Assert.True(second.PullSettings().NeedsRejoin);
        Assert.Equal(SettingsState.NeedsRejoin, second.SettingsState());
        var view = DevicesView.For(SettingsState.NeedsRejoin);
        Assert.True(view.CanJoin && view.CanRecover && view.CanStartNewKey);
        return (second, code);
    }

    [Fact]
    public void ARemovedDeviceThatAsksToJoinIsLetBackIn()
    {
        var (second, _) = RemovedSecond();
        LetIn(second);
        Assert.Equal(SettingsState.Ready, second.SettingsState());
        Assert.Equal(2, second.Devices().Length);
    }

    [Fact]
    public void ARemovedDeviceThatTypesTheRecoveryCodeIsLetBackIn()
    {
        var (second, code) = RemovedSecond();
        second.Recover(code);
        Assert.Equal(SettingsState.Ready, second.SettingsState());
    }

    [Fact]
    public void ARemovedDeviceThatStartsANewKeyGetsAnEmptyFolderAndACode()
    {
        var (second, _) = RemovedSecond();
        var warning = second.NewKeyWarning();
        Assert.NotEmpty(warning.Devices);
        Assert.False(string.IsNullOrWhiteSpace(second.StartNewKey()));
        Assert.Equal(SettingsState.Ready, second.SettingsState());
    }

    // The same rule as the Devices section: every device with a record stays.
    static string[] DevicesKeep(DeviceInfo[] all) => all.Where(d => d.HasRecord).Select(d => d.Id).ToArray();
}
