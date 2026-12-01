using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using uniffi.lazymail_core;
using Windows.Graphics;
using Windows.System;

namespace LazyMail;

public sealed partial class MainWindow : Window
{
    readonly LocalSettings settings;
    SettingsWindow? settingsWindow;

    internal CoreHost Host { get; }

    internal MainWindow(CoreHost host, LocalSettings settings)
    {
        Host = host;
        this.settings = settings;
        InitializeComponent();
        Title = Strings.Get("AppName");
        Version.Text = LazymailCoreMethods.CoreVersion();
        Nav.KeyboardAccelerators.Add(OpenSettingsAccelerator());
        Appearance.Register(this, settings);
        RestoreLayout();
        Closed += (_, _) =>
        {
            SaveLayout();
            settingsWindow?.Close();
        };
        Nav.SelectedItem = Nav.MenuItems[0];
    }

    KeyboardAccelerator OpenSettingsAccelerator()
    {
        // 188 is the comma key.
        var accelerator = new KeyboardAccelerator { Key = (VirtualKey)188, Modifiers = VirtualKeyModifiers.Control };
        accelerator.Invoked += (_, e) =>
        {
            OpenSettings();
            e.Handled = true;
        };
        return accelerator;
    }

    internal void BringForward()
    {
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter)
            presenter.Restore();
        Activate();
    }

    void OnNavigate(NavigationView sender, NavigationViewSelectionChangedEventArgs e)
    {
        var page = (e.SelectedItem as NavigationViewItem)?.Tag switch
        {
            "Today" => typeof(TodayPage),
            "Inbox" => typeof(InboxPage),
            "Organize" => typeof(OrganizePage),
            _ => null,
        };
        if (page is not null) Pages.Navigate(page);
    }

    void OnOpenSettings(object sender, RoutedEventArgs e) => OpenSettings();

    void OpenSettings()
    {
        if (settingsWindow is null)
        {
            settingsWindow = new SettingsWindow(Host, settings, OpenOrganize);
            settingsWindow.Closed += (_, _) => settingsWindow = null;
        }
        settingsWindow.Activate();
    }

    void OpenOrganize()
    {
        Nav.SelectedItem = Nav.MenuItems.OfType<NavigationViewItem>().First(i => i.Tag as string == "Organize");
        BringForward();
    }

    void RestoreLayout()
    {
        var width = settings.Get(LocalKeys.WindowWidth, 0);
        var height = settings.Get(LocalKeys.WindowHeight, 0);
        if (width > 0 && height > 0)
        {
            var rect = new RectInt32(settings.Get(LocalKeys.WindowX, 0), settings.Get(LocalKeys.WindowY, 0), width, height);
            // A window saved on a screen that is gone would open out of reach.
            if (DisplayArea.GetFromRect(rect, DisplayAreaFallback.None) is not null) AppWindow.MoveAndResize(rect);
        }
        if (settings.Get(LocalKeys.WindowMaximized, false) && AppWindow.Presenter is OverlappedPresenter presenter)
            presenter.Maximize();
    }

    void SaveLayout()
    {
        if (AppWindow.Presenter is not OverlappedPresenter presenter) return;
        settings.Set(LocalKeys.WindowMaximized, presenter.State == OverlappedPresenterState.Maximized);
        if (presenter.State != OverlappedPresenterState.Restored) return;
        settings.Set(LocalKeys.WindowX, AppWindow.Position.X);
        settings.Set(LocalKeys.WindowY, AppWindow.Position.Y);
        settings.Set(LocalKeys.WindowWidth, AppWindow.Size.Width);
        settings.Set(LocalKeys.WindowHeight, AppWindow.Size.Height);
    }
}
