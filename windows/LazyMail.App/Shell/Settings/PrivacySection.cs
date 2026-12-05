using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class PrivacySection(SettingsContext ctx) : AiPanels(ctx, "SettingsPrivacy")
{
    protected override bool Wants(CoreEvent e) => e is CoreEvent.SettingsChanged or CoreEvent.KeyReplaced;

    protected override async Task Fill(StackPanel into)
    {
        var values = await SyncedValues();
        into.Children.Add(Heading("PrivacyImages"));
        into.Children.Add(Note(Strings.Get("SettingsImagesBlocked")));
        if (values is null) into.Children.Add(Note(Strings.Get("MailNotSynced")));
        into.Children.Add(Toggle("PrivacyBlockLazyImages", MailPrefs.BlockLazyImages(values), on => Save(c => c.SetBlockLazyImages(on)), values is not null));

        into.Children.Add(Heading("AiCloudRules"));
        into.Children.Add(await CloudRules());

        into.Children.Add(Heading("AiLog"));
        into.Children.Add(await AiLog());
    }
}
