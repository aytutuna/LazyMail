using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class MailSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsMail")
{
    protected override bool Wants(CoreEvent e) => e is CoreEvent.SettingsChanged or CoreEvent.KeyReplaced;

    protected override async Task Fill(StackPanel into)
    {
        var local = Ctx.Local;
        var values = await SyncedValues();
        var synced = values is not null;
        string? Get(string key) => values?.GetValueOrDefault(key);
        Task Put(string key, string value) => Save(c => c.SetSetting(key, value));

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
        into.Children.Add(Toggle("MailPastePlain", SettingValue.Bool(Get(SyncedKeys.PastePlain), false),
            on => Put(SyncedKeys.PastePlain, SettingValue.Text(on)), synced));
    }
}
