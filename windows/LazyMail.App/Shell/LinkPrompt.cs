using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace LazyMail;

static class LinkPrompt
{
    // The person sees the host and the whole address before anything opens.
    public static async Task AskAndOpen(XamlRoot root, Uri uri)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = root,
            Title = Strings.Get("LinkPromptTitle"),
            Content = new StackPanel
            {
                Spacing = 8,
                Children =
                {
                    new TextBlock { Text = string.Format(Strings.Get("LinkPromptHost"), uri.IdnHost), TextWrapping = TextWrapping.Wrap },
                    new TextBlock { Text = uri.AbsoluteUri, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true },
                },
            },
            PrimaryButtonText = Strings.Get("LinkPromptOpen"),
            CloseButtonText = Strings.Get("LinkPromptCancel"),
            DefaultButton = ContentDialogButton.Close,
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary) await Launcher.LaunchUriAsync(uri);
    }
}
