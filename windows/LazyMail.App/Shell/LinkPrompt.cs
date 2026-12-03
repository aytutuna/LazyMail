using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace LazyMail;

static class LinkPrompt
{
    static bool open;

    // The person sees the host and the whole address before anything opens. A request that
    // arrives while a prompt is up is dropped: WinUI shows one dialog at a time.
    public static async Task AskAndOpen(XamlRoot root, Uri uri)
    {
        if (open) return;
        open = true;
        try
        {
            await Ask(root, uri);
        }
        finally
        {
            open = false;
        }
    }

    static async Task Ask(XamlRoot root, Uri uri)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = root,
            RequestedTheme = Appearance.ThemeOf(root),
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
