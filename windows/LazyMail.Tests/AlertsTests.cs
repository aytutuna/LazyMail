using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class AlertsTests
{
    const string Address = "a@x.com";

    static Alerts Make(Dictionary<string, string>? synced)
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-alerts-" + Guid.NewGuid() + ".json");
        var defaults = new NotifyDefaults(new LocalSettings(file), () => Task.FromResult(synced), (_, _) => Task.CompletedTask);
        return new Alerts(_ => Task.FromResult<string?>(Address), defaults, () => Task.FromResult(synced));
    }

    static CoreEvent NewMail(uint added) => new CoreEvent.NewMail("id", added);

    static Dictionary<string, string> Notifying(string value) => new() { [SyncedKeys.NotifyAccount(Address)] = value };

    [Fact]
    public async Task NewMailInAnAccountThatNotifiesIsAnnounced()
    {
        var alert = await Make(Notifying(Notify.All)).For(NewMail(3));
        Assert.Equal(new Alert.NewMail(Address, 3), alert);
    }

    [Fact]
    public async Task AFirstAccountWaitingForTheSyncIsAnnounced()
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-alerts-" + Guid.NewGuid() + ".json");
        var defaults = new NotifyDefaults(new LocalSettings(file), () => Task.FromResult<Dictionary<string, string>?>(null), (_, _) => Task.CompletedTask);
        await defaults.Add(Address, 0);
        var alerts = new Alerts(_ => Task.FromResult<string?>(Address), defaults, () => Task.FromResult<Dictionary<string, string>?>(null));
        Assert.Equal(new Alert.NewMail(Address, 3), await alerts.For(NewMail(3)));
    }

    [Fact]
    public async Task AQuietAccountAnnouncesNothing()
    {
        Assert.Null(await Make(Notifying(Notify.None)).For(NewMail(3)));
    }

    [Fact]
    public async Task AnAccountWithNoValueYetIsQuiet()
    {
        Assert.Null(await Make(null).For(NewMail(3)));
    }

    [Fact]
    public async Task AFolderSyncSaysNothingOnItsOwn()
    {
        var folder = new CoreEvent.FolderSynced("id", "INBOX", new SyncSummary(3, 0, 0));
        Assert.Null(await Make(Notifying(Notify.All)).For(folder));
    }

    [Fact]
    public async Task NothingAddedIsNothingToSay()
    {
        Assert.Null(await Make(Notifying(Notify.All)).For(NewMail(0)));
    }

    [Fact]
    public async Task ARuleNoticeIsAnnouncedUnlessSwitchedOff()
    {
        var notice = new CoreEvent.RuleNotice("id", "r1", "Invoices", 7, "Bank", "Your statement");
        Assert.Equal(new Alert.RuleMatched("Invoices", "Bank", "Your statement"), await Make(null).For(notice));
        var off = new Dictionary<string, string> { [SyncedKeys.NotifyRules] = "false" };
        Assert.Null(await Make(off).For(notice));
    }

    [Fact]
    public async Task AnAccountThatNeedsSignInIsToldOnceUntilItSyncsAgain()
    {
        var alerts = Make(null);
        var stopped = new CoreEvent.NeedsSignIn("id", "The password was refused.");
        Assert.Equal(new Alert.SignInNeeded(Address, "The password was refused."), await alerts.For(stopped));
        Assert.Null(await alerts.For(stopped));
        Assert.Null(await alerts.For(new CoreEvent.FolderSynced("id", "INBOX", new SyncSummary(0, 0, 0))));
        Assert.NotNull(await alerts.For(stopped));
    }

    [Fact]
    public async Task OtherEventsAreLeftAlone()
    {
        Assert.Null(await Make(Notifying(Notify.All)).For(new CoreEvent.AiSignedOut()));
    }
}
