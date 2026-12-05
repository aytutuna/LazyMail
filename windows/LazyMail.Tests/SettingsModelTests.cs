using System.Reflection;
using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class SettingsModelTests
{
    static IEnumerable<string> LocalKeyNames() =>
        typeof(LocalKeys).GetFields(BindingFlags.Public | BindingFlags.Static | BindingFlags.FlattenHierarchy)
            .Where(f => f.IsLiteral)
            .Select(f => (string)f.GetRawConstantValue()!);

    [Fact]
    public void NoDeviceSettingIsSynced()
    {
        foreach (var key in LocalKeyNames()) Assert.False(SyncedKeys.IsSynced(key), key);
    }

    [Fact]
    public void TheMailSettingsAreReadFromTheSyncedStoreOnly()
    {
        // The inbox reads these through SyncedKeys; a device.json copy under the old names would be ignored by Settings.
        var local = LocalKeyNames().ToHashSet();
        Assert.DoesNotContain("conversationList", local);
        Assert.DoesNotContain("markRead", local);
    }

    [Fact]
    public async Task TheFirstAccountsWaitingDefaultIsWhatTheNotificationsPageShows()
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-settings-" + Guid.NewGuid() + ".json");
        try
        {
            var defaults = new NotifyDefaults(new LocalSettings(file), () => Task.FromResult<Dictionary<string, string>?>(null), (_, _) => Task.CompletedTask);
            var first = SyncedKeys.NotifyAccount("a@x.com");
            var second = SyncedKeys.NotifyAccount("b@x.com");
            await defaults.Add("a@x.com", 0);
            await defaults.Add("b@x.com", 1);
            Assert.Equal(Notify.All, Notify.Parse(defaults.Effective(first, null)));
            Assert.Equal(Notify.None, Notify.Parse(defaults.Effective(second, null)));
            var synced = new Dictionary<string, string> { [first] = Notify.None };
            Assert.Equal(Notify.None, Notify.Parse(defaults.Effective(first, synced)));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void TheSharedSettingsAreSyncedAndNotAlsoKeptOnTheDevice()
    {
        string[] shared =
        [
            SyncedKeys.Conversations, SyncedKeys.MarkRead, SyncedKeys.WriteFormat, SyncedKeys.PastePlain,
            SyncedKeys.NotifyRules, SyncedKeys.NotifyAccount("a@x.com"), SyncedKeys.WriteFormatAccount("a@x.com"),
        ];
        var local = LocalKeyNames().ToHashSet();
        foreach (var key in shared)
        {
            Assert.True(SyncedKeys.IsSynced(key), key);
            Assert.DoesNotContain(key, local);
        }
        Assert.Equal(shared.Length, shared.Distinct().Count());
    }

    [Fact]
    public void AnAccountsOwnWriteFormatBeatsTheAppWideOne()
    {
        var values = new Dictionary<string, string>
        {
            [SyncedKeys.WriteFormat] = "plain",
            [SyncedKeys.WriteFormatAccount("work@x.com")] = "rich",
            [SyncedKeys.WriteFormatAccount("odd@x.com")] = "default",
        };
        Assert.Equal("rich", MailPrefs.WriteFormat(values, "Work@X.com"));
        Assert.Equal("plain", MailPrefs.WriteFormat(values, "home@x.com"));
        Assert.Equal("plain", MailPrefs.WriteFormat(values, "odd@x.com"));
        Assert.Equal("rich", MailPrefs.WriteFormat(null, "home@x.com"));
    }

    [Fact]
    public void TheNotifySettingIsKeyedByTheAddressNotTheDevicesAccountId()
    {
        Assert.Equal("notify.account.work@x.com", SyncedKeys.NotifyAccount("Work@X.com"));
        Assert.Equal(SyncedKeys.NotifyAccount("work@x.com"), SyncedKeys.NotifyAccount("WORK@x.com"));
        Assert.True(SyncedKeys.IsSynced(SyncedKeys.NotifyAccount("work@x.com")));
    }

    [Fact]
    public void ARandomKeyIsNotSynced() => Assert.False(SyncedKeys.IsSynced("window.x.mail.conversations"));

    [Fact]
    public void TheInboxReadsWhatSettingsWrites()
    {
        // The values Settings > Mail puts, in the form SettingValue and Pick write them.
        var written = new Dictionary<string, string>
        {
            [SyncedKeys.Conversations] = SettingValue.Text(false),
            [SyncedKeys.MarkRead] = MarkRead.Never,
        };
        Assert.False(MailPrefs.Conversations(written));
        Assert.Equal(MarkRead.Never, MailPrefs.MarkRead(written));
        Assert.True(MailPrefs.Conversations(null));
        Assert.Equal(MarkRead.Delay, MailPrefs.MarkRead(new Dictionary<string, string>()));
    }

    [Fact]
    public void MarkReadFallsBackToTheDelay()
    {
        Assert.Equal(MarkRead.Delay, MarkRead.Parse(null));
        Assert.Equal(MarkRead.Delay, MarkRead.Parse("sometimes"));
        Assert.Equal(MarkRead.Now, MarkRead.Parse("now"));
        Assert.Equal(MarkRead.Never, MarkRead.Parse("never"));
    }

    [Fact]
    public void TheFirstAccountNotifiesAndLaterOnesStartQuiet()
    {
        Assert.Equal(Notify.All, Notify.ForNewAccount(0));
        Assert.Equal(Notify.None, Notify.ForNewAccount(1));
        Assert.Equal(Notify.None, Notify.ForNewAccount(4));
    }

    [Fact]
    public async Task ARequestThatHasGoneDoesNotStopTheOthers()
    {
        var join = new JoinProgress(_ => Task.CompletedTask, nonce =>
            nonce == "gone" ? throw new CoreException.Sync("no such join request") : Task.FromResult<string?>("1234"),
            () => Task.FromResult<IEnumerable<string>>(["here"]));
        await join.Allow("gone");
        await join.Allow("here");

        Assert.Equal([("here", "1234")], await join.Answered());
        Assert.False(join.Waiting("gone"));
    }

    static Task<IEnumerable<string>> Listed() => Task.FromResult<IEnumerable<string>>(["a", "b", "n1"]);

    [Fact]
    public async Task ARequestStaysWaitingWhenTheCheckFailsForAnotherReason()
    {
        var join = new JoinProgress(
            _ => Task.CompletedTask,
            _ => throw new CoreException.Sync("connection dropped"),
            () => throw new CoreException.Sync("connection dropped"));
        await join.Allow("n1");
        Assert.Empty(await join.Answered());
        Assert.True(join.Waiting("n1"));

        var listed = new JoinProgress(_ => Task.CompletedTask, _ => throw new CoreException.Sync("connection dropped"), Listed);
        await listed.Allow("n1");
        Assert.Empty(await listed.Answered());
        Assert.True(listed.Waiting("n1"));
    }

    [Fact]
    public async Task RequestsNoLongerListedAreForgottenAndALostCodeCanBePutBack()
    {
        var join = new JoinProgress(_ => Task.CompletedTask, _ => Task.FromResult<string?>("1234"), Listed);
        await join.Allow("a");
        await join.Allow("b");
        join.Retain(["b"]);
        Assert.False(join.Waiting("a"));
        Assert.True(join.Waiting("b"));

        var answered = await join.Answered();
        Assert.False(join.Waiting("b"));
        join.Restore(answered[0].Nonce);
        Assert.True(join.Waiting("b"));
    }

    [Fact]
    public void ADefaultDoesNotOverwriteAValueAnotherPcSet()
    {
        var home = SyncedKeys.NotifyAccount("home@x.com");
        var work = SyncedKeys.NotifyAccount("work@x.com");
        var synced = new Dictionary<string, string> { [home] = Notify.All };
        var wanted = new Dictionary<string, string> { [home] = Notify.None, [work] = Notify.None };
        var toWrite = Notify.Unset(synced, wanted);
        Assert.Equal([work], toWrite.Keys);
    }

    [Fact]
    public void ADialogClosingInsideARunningActionWaitsForTheActionToEnd()
    {
        var idle = 0;
        var gate = new IdleGate(() => idle++);

        gate.ActionStarted();
        gate.DialogOpened();
        gate.DialogClosed();
        Assert.Equal(0, idle);

        gate.DialogOpened();
        gate.ActionEnded();
        Assert.Equal(0, idle);
        gate.DialogClosed();
        Assert.Equal(1, idle);

        gate.ActionStarted();
        gate.ActionEnded();
        Assert.Equal(1, idle);
    }

    [Fact]
    public void AnActionThatEndsAfterAClosedDialogReleasesTheWaitOnce()
    {
        var idle = 0;
        var gate = new IdleGate(() => idle++);
        gate.ActionStarted();
        gate.DialogOpened();
        gate.DialogClosed();
        gate.ActionEnded();
        Assert.Equal(1, idle);
        Assert.False(gate.DialogOpen);
    }

    [Fact]
    public async Task AnErrorShownByAnActionThatClosedADialogSurvivesTheIdleCall()
    {
        var shown = new List<string>();
        var cleared = 0;
        ActionGuard guard = null!;
        var gate = new IdleGate(() => _ = guard.Run(() => Task.CompletedTask, keepError: true));
        guard = new ActionGuard(gate, () => { cleared++; shown.Clear(); }, e => shown.Add(e.Message));

        await guard.Run(() =>
        {
            gate.DialogOpened();
            gate.DialogClosed();
            throw new InvalidOperationException("wrong code");
        });

        Assert.Equal(["wrong code"], shown);
        Assert.Equal(1, cleared);
    }

    [Fact]
    public async Task ADefaultIsCheckedInsideTheQueuedWriteNotBeforeIt()
    {
        var queue = new AccountQueue();
        var folder = new Dictionary<string, string>();
        var started = new ManualResetEventSlim();
        var release = new ManualResetEventSlim();
        var person = queue.Run(CoreHost.SettingsQueue, () =>
        {
            started.Set();
            release.Wait();
            folder["a"] = "all";
            return 0;
        });
        started.Wait();

        var def = CoreHost.SetIfUnset(queue, folder.GetValueOrDefault, (k, v) => folder[k] = v, "a", "none");
        release.Set();
        await Task.WhenAll(person, def);
        Assert.Equal("all", folder["a"]);
    }

    [Fact]
    public void ADefaultIsDroppedWhenAValueArrivedBeforeItsWrite()
    {
        var folder = new Dictionary<string, string>();
        NotifyDefaults.SetIfUnset(folder.GetValueOrDefault, (k, v) => folder[k] = v, "a", "none");
        Assert.Equal("none", folder["a"]);

        folder["b"] = "all";
        NotifyDefaults.SetIfUnset(folder.GetValueOrDefault, (k, v) => folder[k] = v, "b", "none");
        Assert.Equal("all", folder["b"]);
    }

    [Fact]
    public async Task AllowingWritesTheOfferAndTheCodeComesOnlyAfterTheNewDeviceAnswers()
    {
        var steps = new List<string>();
        var answered = false;
        var join = new JoinProgress(
            nonce => { steps.Add("offer " + nonce); return Task.CompletedTask; },
            nonce => { steps.Add("code " + nonce); return Task.FromResult(answered ? "4821" : null); },
            Listed);

        await join.Allow("n1");
        Assert.True(join.Waiting("n1"));
        Assert.Equal(["offer n1"], steps);

        Assert.Empty(await join.Answered());
        Assert.True(join.Waiting("n1"));

        answered = true;
        var ready = await join.Answered();
        Assert.Equal([("n1", "4821")], ready);
        Assert.False(join.Waiting("n1"));
        Assert.Equal(["offer n1", "code n1", "code n1"], steps);
        Assert.Empty(await join.Answered());
    }

    [Fact]
    public async Task AnAnswerThatCameWhileNoPageWasOpenIsFoundOnReturn()
    {
        var answered = false;
        var join = new JoinProgress(_ => Task.CompletedTask, _ => Task.FromResult(answered ? "4821" : null), Listed);
        Assert.False(join.AnyWaiting);
        await join.Allow("n1");

        // The page is gone and the new device answers; nothing is told about it.
        answered = true;

        Assert.True(join.AnyWaiting);
        Assert.Equal([("n1", "4821")], await join.Answered());
        Assert.False(join.AnyWaiting);
    }

    [Fact]
    public async Task ADeniedRequestStopsWaiting()
    {
        var join = new JoinProgress(_ => Task.CompletedTask, _ => Task.FromResult<string?>("1234"), Listed);
        await join.Allow("n1");
        join.Forget("n1");
        Assert.False(join.Waiting("n1"));
        Assert.Empty(await join.Answered());
    }

    [Fact]
    public void BooleansRoundTripAndKeepTheFallbackForOtherText()
    {
        Assert.True(SettingValue.Bool(SettingValue.Text(true), false));
        Assert.False(SettingValue.Bool(SettingValue.Text(false), true));
        Assert.True(SettingValue.Bool(null, true));
        Assert.False(SettingValue.Bool("yes", false));
    }

    [Fact]
    public void WithoutAnAccountTheDevicesPageOffersNothing()
    {
        var view = DevicesView.For(SettingsState.NoSyncAccount);
        Assert.Equal("DevicesNoSyncAccount", view.Message);
        Assert.False(view.ListsDevices || view.CanSetUp || view.CanJoin || view.CanRecover || view.CanStartNewKey || view.CanChangeDevices);
    }

    [Fact]
    public void WithoutAKeyADeviceCanJoinRecoverOrStartAgainButChangesNothing()
    {
        var view = DevicesView.For(SettingsState.NoKey);
        Assert.True(view.CanSetUp && view.CanJoin && view.CanRecover && view.CanStartNewKey);
        Assert.False(view.ListsDevices || view.CanChangeDevices);
    }

    [Fact]
    public void AfterAKeyChangeADeviceCanJoinAgainRecoverOrStartANewKey()
    {
        var view = DevicesView.For(SettingsState.NeedsRejoin);
        Assert.True(view.CanJoin && view.CanRecover && view.CanStartNewKey);
        Assert.False(view.CanChangeDevices);
    }

    [Fact]
    public void ATwoKeyConflictShowsTheDevicesButAllowsNoChangesToThem()
    {
        var view = DevicesView.For(SettingsState.KeyConflict);
        Assert.True(view.ListsDevices && view.CanRecover && view.CanStartNewKey);
        Assert.False(view.CanChangeDevices || view.CanJoin);
    }

    [Fact]
    public void ADeviceWithTheKeyCanManageTheOthers()
    {
        var view = DevicesView.For(SettingsState.Ready);
        Assert.True(view.ListsDevices && view.CanChangeDevices);
        Assert.False(view.CanSetUp || view.CanJoin || view.CanRecover || view.CanStartNewKey);
    }

    [Fact]
    public void EveryStateMessageHasItsText()
    {
        var resw = Path.Combine(Path.GetDirectoryName(SourceFile())!, "..", "LazyMail.App", "Strings", "en-US", "Resources.resw");
        var names = System.Xml.Linq.XDocument.Load(resw).Descendants("data").Select(d => (string)d.Attribute("name")!).ToHashSet();
        foreach (var state in Enum.GetValues<SettingsState>()) Assert.Contains(DevicesView.For(state).Message, names);
    }

    static string SourceFile([System.Runtime.CompilerServices.CallerFilePath] string path = "") => path;

    [Fact]
    public void EveryStateHasItsOwnMessage()
    {
        var messages = Enum.GetValues<SettingsState>().Select(s => DevicesView.For(s).Message).ToList();
        Assert.Equal(messages.Count, messages.Distinct().Count());
    }

    [Fact]
    public async Task TheFirstAccountsDefaultWaitsForTheSyncAndGoesOutOnce()
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-settings-" + Guid.NewGuid() + ".json");
        try
        {
            var local = new LocalSettings(file);
            Dictionary<string, string>? ready = null;
            var written = new List<(string, string)>();
            var defaults = new NotifyDefaults(local, () => Task.FromResult(ready), (k, v) => { written.Add((k, v)); return Task.CompletedTask; });

            await defaults.Add("a@x.com", 0);
            await defaults.Add("b@x.com", 1);
            Assert.Empty(written);

            ready = [];
            await defaults.Flush();
            Assert.Equal(
                [(SyncedKeys.NotifyAccount("a@x.com"), Notify.All), (SyncedKeys.NotifyAccount("b@x.com"), Notify.None)],
                written.OrderBy(w => w.Item1));

            written.Clear();
            await defaults.Flush();
            Assert.Empty(written);
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public async Task AnAccountAddedWhileTheDefaultsAreBeingWrittenKeepsItsEntry()
    {
        var file = Path.Combine(Path.GetTempPath(), "alazy-settings-" + Guid.NewGuid() + ".json");
        try
        {
            var local = new LocalSettings(file);
            var gate = new TaskCompletionSource();
            var written = new List<string>();
            var defaults = new NotifyDefaults(local, () => Task.FromResult<Dictionary<string, string>?>([]), async (k, _) => { written.Add(k); await gate.Task; });

            var first = Task.Run(() => defaults.Add("a@x.com", 0));
            while (written.Count == 0) await Task.Delay(5);
            var second = Task.Run(() => defaults.Add("b@x.com", 1));
            await Task.Delay(50);
            gate.SetResult();
            await Task.WhenAll(first, second);

            Assert.Equal([SyncedKeys.NotifyAccount("a@x.com"), SyncedKeys.NotifyAccount("b@x.com")], written.Order());
            Assert.Empty(local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void MovingTheSettingsToAMailboxThatHoldsSomeDoesNotSendThePersonToDevices()
    {
        var resources = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "../../../../LazyMail.App/Strings/en-US/Resources.resw"));
        var moving = "SettingsMakeSyncMustJoin";
        var text = System.Text.RegularExpressions.Regex.Match(resources, $"name=\"{moving}\"[^>]*><value>([^<]*)</value>").Groups[1].Value;
        Assert.Contains("{0}", text);
        Assert.Contains("nothing was changed", text);
        Assert.DoesNotContain("Devices", text);
    }
}
