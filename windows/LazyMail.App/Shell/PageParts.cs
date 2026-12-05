using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

// Small building blocks of the Rules and Undo pages, which draw their rows in code.
static class PageParts
{
    static Style Themed(string key) => (Style)Application.Current.Resources[key];

    public static TextBlock Text(string text, string style = "AlazyBody") => new()
    {
        Text = text,
        Style = Themed(style),
        VerticalAlignment = VerticalAlignment.Center,
    };

    public static Button Small(string content, string name, Func<Task> click, string? id = null)
    {
        var button = new Button { Content = content, Style = Themed("AlazyQuietButton") };
        AutomationProperties.SetName(button, name);
        if (id is not null) AutomationProperties.SetAutomationId(button, id);
        button.Click += async (_, _) => await click();
        return button;
    }

    // A line of text with its buttons after it.
    public static StackPanel Row(UIElement first, params UIElement[] rest)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        row.Children.Add(first);
        foreach (var element in rest) row.Children.Add(element);
        return row;
    }

    public static ContentDialog Dialog(XamlRoot root, string title, object content, string primary) => new()
    {
        XamlRoot = root,
        RequestedTheme = Appearance.ThemeOf(root),
        Title = title,
        Content = content,
        PrimaryButtonText = primary,
        CloseButtonText = Strings.Get("Cancel"),
        DefaultButton = ContentDialogButton.Close,
    };

    public static async Task<bool> Confirm(XamlRoot root, string title, string body, string primary) =>
        await Dialog(root, title, new TextBlock { Text = body, TextWrapping = TextWrapping.Wrap }, primary).ShowAsync() == ContentDialogResult.Primary;

    public static string Count(string noun, long n) => n == 1 ? Strings.Get(noun + "One") : string.Format(Strings.Get(noun), n);

    public static string When(long seconds) => DateTimeOffset.FromUnixTimeSeconds(seconds).ToLocalTime().ToString("g");
}
