using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class AlertsTests
{
    const string Address = "a@x.com";

    static Alerts Make(Dictionary<string, string>? synced, bool inbox = true)
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-alerts-" + Guid.NewGuid() + ".json");
        var defaults = new NotifyDefaults(new LocalSettings(file), () => Task.FromResult(synced), (_, _) => Task.CompletedTask);
        return new Alerts(_ => Task.FromResult<string?>(Address), (_, _) => Task.FromResult(inbox), defaults, () => Task.FromResult(synced));
    }

    static CoreEvent Synced(uint added) => new CoreEvent.FolderSynced("id", "INBOX", new SyncSummary(added, 0, 0));

    static Dictionary<string, string> Notifying(string value) => new() { [SyncedKeys.NotifyAccount(Address)] = value };

    [Fact]
    public async Task NewMailInAnAccountThatNotifiesIsAnnounced()
    {
        var alert = await Make(Notifying(Notify.All)).For(Synced(3));
        Assert.Equal(new Alert.NewMail(Address, 3), alert);
    }

    [Fact]
    public async Task AQuietAccountAnnouncesNothing()
    {
        Assert.Null(await Make(Notifying(Notify.None)).For(Synced(3)));
    }

    [Fact]
    public async Task AnAccountWithNoValueYetIsQuiet()
    {
        Assert.Null(await Make(null).For(Synced(3)));
    }

    [Fact]
    public async Task OnlyTheInboxCounts()
    {
        Assert.Null(await Make(Notifying(Notify.All), inbox: false).For(Synced(3)));
    }

    [Fact]
    public async Task NothingAddedIsNothingToSay()
    {
        Assert.Null(await Make(Notifying(Notify.All)).For(Synced(0)));
    }

    [Fact]
    public async Task TheFirstDownloadOfANewAccountIsNotAnnounced()
    {
        var alerts = Make(Notifying(Notify.All));
        alerts.Quiet("id");
        Assert.Null(await alerts.For(Synced(500)));
        Assert.Equal(new Alert.NewMail(Address, 2), await alerts.For(Synced(2)));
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
    public async Task OtherEventsAreLeftAlone()
    {
        Assert.Null(await Make(Notifying(Notify.All)).For(new CoreEvent.AiSignedOut()));
    }
}
