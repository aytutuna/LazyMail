using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class FirstRunTests
{
    static FirstRunFlow Fresh(List<FirstRunStep>? saved = null) =>
        FirstRunFlow.Open(null, null, hasAccounts: false, flow => saved?.Add(flow.Step));

    static FirstRunFlow AtAccount()
    {
        var flow = Fresh();
        flow.Begin();
        flow.Choose(AiChoice.Hosted);
        return flow;
    }

    [Fact]
    public void TheStepsComeInTheOrderOfSection23AndEachMoveIsSaved()
    {
        var saved = new List<FirstRunStep>();
        var flow = Fresh(saved);
        Assert.Equal(FirstRunStep.Welcome, flow.Step);
        Assert.True(flow.FillsPage);

        flow.Begin();
        flow.Choose(AiChoice.Hosted);
        Assert.Equal(FirstRunStep.Account, flow.Step);
        flow.AccountAdded("a1", new AccountOutcome.Created("CODE"));
        // Step 4: the Today page takes over from here.
        Assert.False(flow.FillsPage);
        Assert.Equal(FirstRunStep.Backup, flow.Step);
        Assert.Equal("CODE", flow.RecoveryCode);
        flow.BackupDone();
        Assert.Null(flow.RecoveryCode);
        flow.TrayAnswered();
        flow.CrashAnswered();
        Assert.Equal(FirstRunStep.Organize, flow.Step);
        flow.Finished();
        Assert.False(flow.Active);

        Assert.Equal(
            [FirstRunStep.Ai, FirstRunStep.Account, FirstRunStep.Backup, FirstRunStep.Tray, FirstRunStep.Crash, FirstRunStep.Organize, FirstRunStep.Done],
            saved);
    }

    [Fact]
    public void AStepOnlyMovesFromTheStepItAnswers()
    {
        var flow = Fresh();
        flow.TrayAnswered();
        flow.Finished();
        flow.Choose(AiChoice.Later);
        Assert.Equal(FirstRunStep.Welcome, flow.Step);
        Assert.Equal(AiChoice.Hosted, flow.Ai);
    }

    [Fact]
    public void LaterLeavesOutOrganizeBecauseThereIsNoEngine()
    {
        var flow = Fresh();
        flow.Begin();
        flow.Choose(AiChoice.Later);
        flow.AccountAdded("a1", new AccountOutcome.NoSync());
        Assert.Equal(FirstRunStep.Tray, flow.Step);
        flow.TrayAnswered();
        flow.CrashAnswered();
        Assert.Equal(FirstRunStep.Done, flow.Step);
    }

    [Fact]
    public void AnAccountWithNoMailboxHasNothingToBackUp()
    {
        var flow = AtAccount();
        flow.AccountAdded("a1", new AccountOutcome.NoSync());
        Assert.Equal(FirstRunStep.Tray, flow.Step);
        Assert.Null(flow.RecoveryCode);
    }

    [Fact]
    public void AMailboxThatAlreadyKeepsSettingsGoesToTheJoinStepBeforeAnythingElse()
    {
        var flow = AtAccount();
        flow.AccountAdded("a1", new AccountOutcome.MustJoin());
        Assert.Equal(FirstRunStep.Join, flow.Step);
        Assert.True(flow.FillsPage);
        flow.Joined(backupPossible: true);
        Assert.Equal(FirstRunStep.Backup, flow.Step);
    }

    [Fact]
    public void JoiningWithoutARecoveryPossibilitySkipsTheBackup()
    {
        var flow = AtAccount();
        flow.AccountAdded("a1", new AccountOutcome.MustJoin());
        flow.Joined(backupPossible: false);
        Assert.Equal(FirstRunStep.Tray, flow.Step);
    }

    [Fact]
    public void AFailedSetupStaysOnTheAccountStepWithItsDetailAndBothWaysOn()
    {
        var flow = AtAccount();
        flow.AccountAdded("a1", new AccountOutcome.Failed("no answer"));
        Assert.Equal(FirstRunStep.Account, flow.Step);
        Assert.Equal("no answer", flow.FailedDetail);
        Assert.Equal("a1", flow.AccountId);

        flow.SetupRetried(new AccountOutcome.Failed("still no answer"));
        Assert.Equal("still no answer", flow.FailedDetail);
        flow.SetupRetried(new AccountOutcome.Created("CODE"));
        Assert.Equal(FirstRunStep.Backup, flow.Step);
        Assert.Null(flow.FailedDetail);
    }

    [Fact]
    public void ContinuingWithoutSyncLeavesTheAccountWorkingForMail()
    {
        var flow = AtAccount();
        flow.AccountAdded("a1", new AccountOutcome.Failed("no answer"));
        flow.ContinueWithoutSync();
        Assert.Equal(FirstRunStep.Tray, flow.Step);
    }

    [Fact]
    public void ARetryBeforeAnAccountExistsDoesNothing()
    {
        var flow = AtAccount();
        flow.SetupRetried(new AccountOutcome.Created("CODE"));
        Assert.Equal(FirstRunStep.Account, flow.Step);
    }

    static async Task<List<(string Id, bool On)>> Allowed(FirstRunFlow flow)
    {
        var written = new List<(string, bool)>();
        await flow.ApplyAfterAccount((id, on) =>
        {
            written.Add((id, on));
            return Task.CompletedTask;
        });
        return written;
    }

    [Fact]
    public async Task TheCloudAllowanceIsNotWrittenBeforeAnAccountExists()
    {
        var flow = AtAccount();
        Assert.Empty(await Allowed(flow));
        flow.AccountAdded("a1", new AccountOutcome.MustJoin());
        Assert.Equal([("a1", true)], await Allowed(flow));
    }

    [Theory]
    [InlineData(AiChoice.Hosted, true)]
    [InlineData(AiChoice.Cloud, true)]
    [InlineData(AiChoice.Local, false)]
    [InlineData(AiChoice.Server, false)]
    [InlineData(AiChoice.Later, false)]
    public async Task OnlyAHostedOrCloudChoiceAllowsTheAccount(AiChoice choice, bool allowed)
    {
        var flow = Fresh();
        flow.Begin();
        flow.Choose(choice);
        flow.AccountAdded("a1", new AccountOutcome.NoSync());
        Assert.Equal(allowed, (await Allowed(flow)).Count == 1);
    }

    [Theory]
    [InlineData(null, false, FirstRunStep.Welcome)]
    // Accounts from before the first run existed belong to a person who was never asked.
    [InlineData(null, true, FirstRunStep.Done)]
    [InlineData("Done", false, FirstRunStep.Done)]
    [InlineData("Ai", false, FirstRunStep.Ai)]
    // The account is made; the steps that need it are what is left.
    [InlineData("Account", true, FirstRunStep.Tray)]
    [InlineData("Join", true, FirstRunStep.Join)]
    [InlineData("Backup", true, FirstRunStep.Backup)]
    // An account that is gone starts over.
    [InlineData("Backup", false, FirstRunStep.Welcome)]
    [InlineData("nonsense", false, FirstRunStep.Welcome)]
    public void ARestartCarriesOnFromTheSavedStep(string? saved, bool hasAccounts, FirstRunStep expected) =>
        Assert.Equal(expected, FirstRunFlow.Open(saved, null, hasAccounts, _ => { }).Step);

    [Fact]
    public void TheSavedChoiceOfAiComesBack()
    {
        Assert.Equal(AiChoice.Later, FirstRunFlow.Open("Tray", "Later", true, _ => { }).Ai);
        Assert.Equal(AiChoice.Hosted, FirstRunFlow.Open("Tray", "nonsense", true, _ => { }).Ai);
    }

    [Fact]
    public void EveryAnswerOfTheFirstRunStaysOnThisPc()
    {
        foreach (var key in new[] { LocalKeys.FirstRunStep, LocalKeys.FirstRunAi, LocalKeys.FirstRunDone, LocalKeys.Tray, LocalKeys.CrashReports })
            Assert.False(SyncedKeys.IsSynced(key), key);
    }

    [Fact]
    public async Task TheNotificationDefaultOfTheFirstAccountWaitsOnThisPcUntilTheSyncIsReady()
    {
        var dir = Path.Combine(Path.GetTempPath(), "alazy-test-" + Guid.NewGuid());
        try
        {
            var local = new LocalSettings(Path.Combine(dir, "device.json"));
            var written = new List<string>();
            var defaults = new NotifyDefaults(local, () => Task.FromResult<Dictionary<string, string>?>(null), (key, _) =>
            {
                written.Add(key);
                return Task.CompletedTask;
            });
            await defaults.Add("me@example.com", 0);
            Assert.Empty(written);
            Assert.Equal(Notify.All, local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, [])[SyncedKeys.NotifyAccount("me@example.com")]);
        }
        finally
        {
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
        }
    }

    static DeviceInfo Device(string id, string name, bool record = true) =>
        new(id, name, false, false, null, null, 0, record, false);

    [Fact]
    public void OnlyDevicesWithARecordAreKeptAndTheRestAreCounted()
    {
        DeviceInfo[] shown = [Device("a", "Laptop"), Device("b", "", record: false), Device("c", "Desktop")];
        Assert.Equal(["a", "c"], BackupOffer.Keep(shown));
        Assert.Equal(1, BackupOffer.WouldLose(shown));
    }

    [Fact]
    public async Task ADeviceThatJoinedWhileTheListWasShownIsListedAgainInsteadOfDropped()
    {
        DeviceInfo[] now = [Device("a", "Laptop"), Device("b", "Phone")];
        var reissued = new List<string[]>();
        var offer = new BackupOffer(
            () => Task.FromResult(now),
            keep =>
            {
                reissued.Add(keep);
                if (keep.Length != now.Length) throw new CoreException.Sync("the devices in the folder are not the ones that were shown");
                return Task.FromResult("NEW-CODE");
            });

        var shown = new[] { now[0] };
        var (code, changed) = await offer.Reissue(shown);
        Assert.Null(code);
        Assert.Equal(["a", "b"], changed!.Select(d => d.Id));

        var (made, again) = await offer.Reissue(changed!);
        Assert.Equal("NEW-CODE", made);
        Assert.Null(again);
        Assert.Equal(["a", "b"], reissued[^1]);
    }

    [Fact]
    public async Task OtherFailuresOfTheReissueAreNotHidden()
    {
        var offer = new BackupOffer(() => Task.FromResult<DeviceInfo[]>([]), _ => throw new CoreException.Sync("the settings folder could not be read"));
        await Assert.ThrowsAsync<CoreException.Sync>(() => offer.Reissue([]));
    }

    static CoreEvent Progress(string folder, uint done, uint total) =>
        new CoreEvent.Progress("a1", folder, SyncPhase.Headers, done, total, 0, null);

    static CoreEvent Synced(string folder) => new CoreEvent.FolderSynced("a1", folder, new SyncSummary(0, 0, 0));

    static (string, string)[] Folders(params string[] names) => names.Select(n => ("a1", n)).ToArray();

    [Fact]
    public void TheDownloadIsOverWhenEveryFolderOfTheAccountHasSynced()
    {
        var watch = new DownloadWatch();
        var folders = Folders("INBOX", "Sent", "Archive");
        Assert.False(watch.Finished(folders));
        watch.Apply(Progress("INBOX", 10, 100));
        Assert.Equal((10u, 100u), watch.Latest);
        watch.Apply(Synced("INBOX"));
        // Sent has not started yet: the core syncs one folder after another.
        Assert.False(watch.Finished(folders));
        watch.Apply(Progress("Sent", 1, 5));
        watch.Apply(Synced("Sent"));
        Assert.False(watch.Finished(folders));
        watch.Apply(Synced("Archive"));
        Assert.True(watch.Finished(folders));
    }

    [Fact]
    public void AFolderTheServerRefusesIsNotWaitedFor()
    {
        var watch = new DownloadWatch();
        watch.Apply(Synced("INBOX"));
        watch.Apply(new CoreEvent.FolderFailed("a1", "Sent", "refused"));
        Assert.True(watch.Finished(Folders("INBOX", "Sent")));
    }

    [Fact]
    public void NoFoldersIsNotADownloadThatFinished()
    {
        var watch = new DownloadWatch();
        watch.Apply(Synced("INBOX"));
        Assert.False(watch.Finished([]));
    }

    [Fact]
    public void ASyncedFolderOfAnotherAccountDoesNotCount()
    {
        var watch = new DownloadWatch();
        watch.Apply(new CoreEvent.FolderSynced("a2", "INBOX", new SyncSummary(0, 0, 0)));
        Assert.False(watch.Finished(Folders("INBOX")));
    }
}
