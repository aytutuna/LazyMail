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
    public void TheSharedSettingsAreSyncedAndNotAlsoKeptOnTheDevice()
    {
        string[] shared =
        [
            SyncedKeys.Conversations, SyncedKeys.MarkRead, SyncedKeys.WriteFormat, SyncedKeys.PastePlain,
            SyncedKeys.NotifyRules, SyncedKeys.NotifyAccount("a@x.com"),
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
    public void TheNotifySettingIsKeyedByTheAddressNotTheDevicesAccountId()
    {
        Assert.Equal("notify.account.work@x.com", SyncedKeys.NotifyAccount("Work@X.com"));
        Assert.Equal(SyncedKeys.NotifyAccount("work@x.com"), SyncedKeys.NotifyAccount("WORK@x.com"));
        Assert.True(SyncedKeys.IsSynced(SyncedKeys.NotifyAccount("work@x.com")));
    }

    [Fact]
    public void ARandomKeyIsNotSynced() => Assert.False(SyncedKeys.IsSynced("window.x.mail.conversations"));

    [Fact]
    public void MarkReadFallsBackToTheDelay()
    {
        Assert.Equal(MarkRead.Delay, MarkRead.Parse(null));
        Assert.Equal(MarkRead.Delay, MarkRead.Parse("sometimes"));
        Assert.Equal(MarkRead.Now, MarkRead.Parse("now"));
        Assert.Equal(MarkRead.Never, MarkRead.Parse("never"));
    }

    [Fact]
    public void OnlyTheFirstAccountNotifiesUntilTheSettingSaysOtherwise()
    {
        Assert.Equal(Notify.All, Notify.Parse(null, 0));
        Assert.Equal(Notify.None, Notify.Parse(null, 1));
        Assert.Equal(Notify.None, Notify.Parse("garbage", 2));
        Assert.Equal(Notify.All, Notify.Parse("all", 1));
        Assert.Equal(Notify.None, Notify.Parse("none", 0));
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
    public void AfterAKeyChangeADeviceCanJoinAgainOrRecover()
    {
        var view = DevicesView.For(SettingsState.NeedsRejoin);
        Assert.True(view.CanJoin && view.CanRecover);
        Assert.False(view.CanStartNewKey || view.CanChangeDevices);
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
}
