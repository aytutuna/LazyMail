using uniffi.lazymail_core;

namespace LazyMail.FixtureTests;

public class FirstRunTests : IDisposable
{
    sealed class PlainKey : WrappingKey
    {
        public byte[] Wrap(byte[] aad, byte[] plain) => plain;

        public byte[] Unwrap(byte[] aad, byte[] wrapped) => wrapped;
    }

    sealed class NoTokens : TokenProvider
    {
        public string AccessToken(string accountId, string address, TokenResource resource) => throw new TokenFailure.InteractionRequired();
    }

    readonly List<(Core Core, string Dir)> cores = [];

    Core Open(string name)
    {
        var dir = Path.Combine(Path.GetTempPath(), "alazy-fixture-" + Guid.NewGuid());
        Directory.CreateDirectory(dir);
        var core = new Core(dir, name, new PlainKey(), new NoTokens());
        cores.Add((core, dir));
        return core;
    }

    public void Dispose()
    {
        foreach (var (core, dir) in cores)
        {
            core.Dispose();
            Directory.Delete(dir, true);
        }
    }

    static string AddLocalAccount(Core core) => core.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false)).Account.Id;

    // The first device, ready, and a second one on the same settings folder that has no key yet.
    (Core First, Core Second) TwoDevices()
    {
        var first = Open("First PC");
        AddLocalAccount(first);
        first.SeedDemoMailbox(first.Accounts()[0].Id, 5);
        var second = Open("Second PC");
        second.JoinDemoSettingsOf(AddLocalAccount(second), first);
        return (first, second);
    }

    static void LetIn(Core first, Core second)
    {
        second.RequestJoin();
        var request = first.JoinRequests().Single(r => r.Name == "Second PC");
        first.OfferJoin(request.Nonce);
        var offer = second.JoinOffers().Single();
        var shown = first.JoinCode(request.Nonce)!;
        first.ApproveJoin(request.Nonce, offer.Code);
        second.FinishJoin(offer.DeviceId, shown);
    }

    BackupOffer OfferOf(Core core) => new(() => Task.Run(core.Devices), keep => Task.Run(() => core.ReissueRecovery(keep)));

    [Fact]
    public async Task ADeviceThatJoinsBetweenTheListAndTheReissueIsShownAndKeptNotDropped()
    {
        var (first, second) = TwoDevices();
        var offer = OfferOf(first);
        var shown = await offer.Devices();
        Assert.Single(shown);

        LetIn(first, second);

        var (code, changed) = await offer.Reissue(shown);
        Assert.Null(code);
        Assert.Equal(2, changed!.Length);

        var (made, again) = await offer.Reissue(changed);
        Assert.False(string.IsNullOrWhiteSpace(made));
        Assert.Null(again);
        Assert.Equal(2, first.Devices().Count(d => d.HasRecord));
        Assert.Equal(SettingsState.Ready, first.SettingsState());
    }

    [Fact]
    public async Task ANewCodeForTheDevicesThatWereShownKeepsThemAll()
    {
        var (first, second) = TwoDevices();
        LetIn(first, second);
        var offer = OfferOf(first);
        var shown = await offer.Devices();
        var (code, changed) = await offer.Reissue(shown);
        Assert.False(string.IsNullOrWhiteSpace(code));
        Assert.Null(changed);
        Assert.Equal(shown.Length, first.Devices().Length);
    }

    [Fact]
    public void ADeviceThatJoinedThroughTheOtherOnesCodeIsReadyForTheBackupStep()
    {
        var (first, second) = TwoDevices();
        Assert.Equal(SettingsState.NoKey, second.SettingsState());
        LetIn(first, second);
        Assert.Equal(SettingsState.Ready, second.SettingsState());
    }

    [Fact]
    public void ASecondDeviceOfAMailboxWithSettingsMustJoinAndWritesNothing()
    {
        var (first, second) = TwoDevices();
        var before = first.Settings();

        var outcome = AccountOutcome.Of(second.SetupSettings());

        Assert.IsType<AccountOutcome.MustJoin>(outcome);
        Assert.Equal(SettingsState.NoKey, second.SettingsState());
        Assert.Equal(SettingsState.Ready, first.SettingsState());
        Assert.Equal(before, first.Settings());
    }
}
