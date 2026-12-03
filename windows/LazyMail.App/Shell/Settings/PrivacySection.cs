using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

sealed class PrivacySection(SettingsContext ctx) : AiPanels(ctx, "SettingsPrivacy")
{
    protected override async Task Fill(StackPanel into)
    {
        into.Children.Add(Heading("PrivacyImages"));
        into.Children.Add(Note(Strings.Get("SettingsImagesBlocked")));

        into.Children.Add(Heading("AiCloudRules"));
        into.Children.Add(await CloudRules());

        into.Children.Add(Heading("AiLog"));
        into.Children.Add(await AiLog());
    }
}
