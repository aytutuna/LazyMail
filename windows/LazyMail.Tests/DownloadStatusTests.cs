using System.Globalization;
using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class DownloadStatusTests
{
    static readonly CultureInfo En = CultureInfo.GetCultureInfo("en-US");

    static CoreEvent.Progress Progress(string folder, uint done, uint total = 4000, double rate = 35, ulong? left = 120, string account = "a") =>
        new(account, folder, SyncPhase.Headers, done, total, rate, left);

    [Fact]
    public void TheInboxComesFirstThenTheOthersByName()
    {
        var status = new DownloadStatus();
        Assert.True(status.Apply(Progress("Sent", 5)));
        Assert.True(status.Apply(Progress("Archive", 5)));
        Assert.True(status.Apply(Progress("INBOX", 5)));
        Assert.Equal(["INBOX", "Archive", "Sent"], status.Folders.Select(p => p.Folder));
        Assert.True(status.Active);
    }

    [Fact]
    public void AFolderLeavesWhenItIsDoneOrSynced()
    {
        var status = new DownloadStatus();
        status.Apply(Progress("INBOX", 5));
        status.Apply(Progress("Sent", 5));
        Assert.True(status.Apply(Progress("INBOX", 4000)));
        Assert.Equal(["Sent"], status.Folders.Select(p => p.Folder));
        Assert.True(status.Apply(new CoreEvent.FolderSynced("a", "Sent", new SyncSummary(1, 0, 0))));
        Assert.False(status.Active);
        Assert.False(status.Apply(new CoreEvent.FolderSynced("a", "Sent", new SyncSummary(1, 0, 0))));
    }

    [Fact]
    public void AnAccountThatNeedsSigningInStopsShowingItsDownload()
    {
        var status = new DownloadStatus();
        status.Apply(Progress("INBOX", 5));
        status.Apply(Progress("Sent", 5));
        status.Apply(Progress("INBOX", 5, account: "b"));
        status.Apply(new CoreEvent.DownloadLimit("a", 1_800_000_000));
        Assert.True(status.Apply(new CoreEvent.NeedsSignIn("a", "The password was refused.")));
        Assert.Equal(["b"], status.Folders.Select(p => p.AccountId));
        Assert.Empty(status.Limits);
        Assert.False(status.Apply(new CoreEvent.NeedsSignIn("a", "The password was refused.")));
    }

    [Fact]
    public void ALimitIsShownUntilTheDownloadMovesAgain()
    {
        var status = new DownloadStatus();
        Assert.True(status.Apply(new CoreEvent.DownloadLimit("a", 1_800_000_000)));
        Assert.True(status.Active);
        Assert.Single(status.Limits);
        status.Apply(Progress("INBOX", 10));
        Assert.Empty(status.Limits);
    }

    [Fact]
    public void ALimitEndsWithTheFinalWordOfTheResumedDownloadToo()
    {
        var status = new DownloadStatus();
        status.Apply(new CoreEvent.DownloadLimit("a", 1_800_000_000));
        status.Apply(new CoreEvent.DownloadLimit("b", 1_800_000_000));
        Assert.True(status.Apply(Progress("INBOX", 4000)));
        Assert.True(status.Apply(new CoreEvent.FolderSynced("b", "INBOX", new SyncSummary(0, 0, 0))));
        Assert.Empty(status.Limits);
        Assert.False(status.Active);
    }

    [Fact]
    public void OtherEventsChangeNothing()
    {
        Assert.False(new DownloadStatus().Apply(new CoreEvent.UsesGraph("a")));
    }

    [Fact]
    public void ALineSaysHowFarHowFastAndHowLong()
    {
        Assert.Equal("Inbox: 1,200 of 4,000, 35 a second, about 2 minutes left", DownloadStatus.Line(Progress("INBOX", 1200), En));
        Assert.Equal("Sent: 3 of 9", DownloadStatus.Line(Progress("Sent", 3, 9, 0.2, null), En));
    }

    [Theory]
    [InlineData(20UL, "less than a minute left")]
    [InlineData(90UL, "about 2 minutes left")]
    [InlineData(3900UL, "about 1 h 5 min left")]
    public void TimeLeftIsRounded(ulong seconds, string expected) => Assert.Equal(expected, DownloadStatus.TimeLeft(seconds));
}
