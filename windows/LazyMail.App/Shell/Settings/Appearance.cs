using Microsoft.UI.Xaml;

namespace LazyMail;

// Light, dark or the system's, applied to every open window and kept on this PC.
static partial class Appearance
{
    public const string System = "system";
    public const string Light = "light";
    public const string Dark = "dark";

    static readonly List<Window> windows = [];
    static string current = System;

    public static void Register(Window window, LocalSettings settings)
    {
        current = settings.Get(LocalKeys.Appearance, System);
        windows.Add(window);
        Apply(window);
        window.Closed += (_, _) => windows.Remove(window);
    }

    public static void Set(LocalSettings settings, string value)
    {
        settings.Set(LocalKeys.Appearance, value);
        current = value;
        foreach (var window in windows) Apply(window);
    }

    // A dialog sits above the window, not inside it, so it has to be told which theme the window uses.
    public static ElementTheme ThemeOf(XamlRoot root) => (root.Content as FrameworkElement)?.RequestedTheme ?? ElementTheme.Default;

    static void Apply(Window window)
    {
        if (window.Content is FrameworkElement root)
            root.RequestedTheme = current switch { Light => ElementTheme.Light, Dark => ElementTheme.Dark, _ => ElementTheme.Default };
    }
}
