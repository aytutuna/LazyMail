using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class NotificationsSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsNotifications")
{
    protected override bool Wants(CoreEvent e) => e is CoreEvent.SettingsChanged or CoreEvent.KeyReplaced;

    protected override async Task Fill(StackPanel into)
    {
        var values = await SyncedValues();
        var synced = values is not null;
        string? Get(string key) => values?.GetValueOrDefault(key);
        Task Put(string key, string value) => Save(c => c.SetSetting(key, value));

        if (!synced) into.Children.Add(Note(Strings.Get("MailNotSynced")));
        into.Children.Add(Note(Strings.Get("NotifyBody")));
        var accounts = await Host.Read(c => c.Accounts());
        foreach (var account in accounts)
        {
            var key = SyncedKeys.NotifyAccount(account.Address);
            var picker = Pick("NotifyAccount",
                [new(Notify.All, Strings.Get("NotifyAll")), new(Notify.None, Strings.Get("NotifyNone"))],
                Notify.Parse(Get(key)), value => Put(key, value), synced);
            picker.Header = string.Format(Strings.Get("NotifyAccountNamed"), account.Address);
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(picker, (string)picker.Header);
            into.Children.Add(picker);
        }
        into.Children.Add(Toggle("NotifyRules", SettingValue.Bool(Get(SyncedKeys.NotifyRules), true),
            on => Put(SyncedKeys.NotifyRules, SettingValue.Text(on)), synced));
    }
}
