using Microsoft.UI.Xaml;

namespace LazyMail;

// TODO: the sections come with the settings slice.
sealed class SettingsWindow : Window
{
    public SettingsWindow() => Title = Strings.Get("SettingsTitle");
}
