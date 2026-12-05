using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class MailSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsMail")
{
    const string WriteFormatDefault = "default";

    protected override bool Wants(CoreEvent e) => e is CoreEvent.SettingsChanged or CoreEvent.KeyReplaced;

    protected override async Task Fill(StackPanel into)
    {
        var local = Ctx.Local;
        var values = await SyncedValues();
        var synced = values is not null;
        string? Get(string key) => values?.GetValueOrDefault(key);

        into.Children.Add(Heading("MailReading"));
        into.Children.Add(Toggle("MailReadingBelow", local.Get(LocalKeys.ReadingPaneBelow, false), on =>
        {
            local.Set(LocalKeys.ReadingPaneBelow, on);
            return Task.CompletedTask;
        }));
        if (!synced) into.Children.Add(Note(Strings.Get("MailNotSynced")));
        into.Children.Add(Toggle("MailConversations", SettingValue.Bool(Get(SyncedKeys.Conversations), true),
            on => Put(SyncedKeys.Conversations, SettingValue.Text(on)), synced));
        into.Children.Add(Pick("MailMarkRead",
            [new(MarkRead.Delay, Strings.Get("MailMarkReadDelay")), new(MarkRead.Now, Strings.Get("MailMarkReadNow")), new(MarkRead.Never, Strings.Get("MailMarkReadNever"))],
            MarkRead.Parse(Get(SyncedKeys.MarkRead)), value => Put(SyncedKeys.MarkRead, value), synced));
        into.Children.Add(Note(Strings.Get("SettingsImagesBlocked")));

        into.Children.Add(Heading("MailWriting"));
        into.Children.Add(Pick("MailWriteFormat",
            [new("rich", Strings.Get("MailWriteRich")), new("plain", Strings.Get("MailWritePlain"))],
            Get(SyncedKeys.WriteFormat) == "plain" ? "plain" : "rich", value => Put(SyncedKeys.WriteFormat, value), synced));
        var accounts = await Host.Read(c => c.Accounts());
        if (accounts.Length > 1)
        {
            foreach (var account in accounts)
            {
                var key = SyncedKeys.WriteFormatAccount(account.Address);
                var own = Get(key);
                var picker = Pick("MailWriteFormat",
                    [new(WriteFormatDefault, Strings.Get("MailWriteSame")), new("rich", Strings.Get("MailWriteRich")), new("plain", Strings.Get("MailWritePlain"))],
                    own is "rich" or "plain" ? own : WriteFormatDefault, value => Put(key, value), synced);
                picker.Header = string.Format(Strings.Get("MailWriteFormatNamed"), account.Address);
                Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(picker, (string)picker.Header);
                into.Children.Add(picker);
            }
        }
        into.Children.Add(Toggle("MailPastePlain", SettingValue.Bool(Get(SyncedKeys.PastePlain), false),
            on => Put(SyncedKeys.PastePlain, SettingValue.Text(on)), synced));
    }
}
