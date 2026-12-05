using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.Graphics;
using Windows.System;

namespace LazyMail;

public sealed partial class MainWindow : Window
{
    readonly LocalSettings settings;
    SettingsWindow? settingsWindow;

    internal CoreHost Host { get; }
    // Kept here, not on the Inbox page, so Undo survives a visit to another page.
    internal MailActions Actions { get; }

    // Set by Quit, so closing the window then ends the app even with the tray on.
    bool quitting;

    internal MainWindow(CoreHost host, LocalSettings settings)
    {
        Host = host;
        Actions = new MailActions(host);
        this.settings = settings;
        InitializeComponent();
        Title = Strings.Get("AppName");
        Root.KeyboardAccelerators.Add(OpenSettingsAccelerator());
        Root.KeyboardAccelerators.Add(NewMailAccelerator());
        Appearance.Register(this, settings);
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(TitleBar);
        AppWindow.TitleBar.ButtonBackgroundColor = Colors.Transparent;
        AppWindow.TitleBar.ButtonInactiveBackgroundColor = Colors.Transparent;
        Root.ActualThemeChanged += (_, _) => MatchCaptionButtons();
        MatchCaptionButtons();
        RestoreLayout();
        AppWindow.Closing += (_, e) =>
        {
            if (quitting || !App.Running!.HidesToTray) return;
            e.Cancel = true;
            SaveLayout();
            AppWindow.Hide();
            App.Running.HiddenToTray();
        };
        Closed += (_, _) =>
        {
            SaveLayout();
            settingsWindow?.Close();
        };
        ((RadioButton)Rail.Children[0]).IsChecked = true;
    }

    KeyboardAccelerator NewMailAccelerator()
    {
        var accelerator = new KeyboardAccelerator { Key = VirtualKey.N, Modifiers = VirtualKeyModifiers.Control };
        accelerator.Invoked += (_, e) =>
        {
            NewMail();
            e.Handled = true;
        };
        return accelerator;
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

    // The caption buttons follow the system theme unless told, which shows when the app forces its own.
    // Forcing a theme leaves the caption buttons' hover and inactive colors on the system's, which
    // can be unreadable against the other theme.
    void MatchCaptionButtons()
    {
        var dark = Root.ActualTheme == ElementTheme.Dark;
        var text = dark ? Colors.White : Colors.Black;
        var bar = AppWindow.TitleBar;
        bar.ButtonForegroundColor = text;
        bar.ButtonHoverForegroundColor = text;
        bar.ButtonPressedForegroundColor = text;
        bar.ButtonInactiveForegroundColor = dark ? ColorHelper.FromArgb(255, 150, 150, 150) : ColorHelper.FromArgb(255, 120, 120, 120);
        bar.ButtonHoverBackgroundColor = ColorHelper.FromArgb(26, text.R, text.G, text.B);
        bar.ButtonPressedBackgroundColor = ColorHelper.FromArgb(51, text.R, text.G, text.B);
    }

    internal void Quit()
    {
        quitting = true;
        Close();
    }

    internal void BringForward()
    {
        AppWindow.Show();
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter)
            presenter.Restore();
        Activate();
    }

    void OnNavigate(object sender, RoutedEventArgs e)
    {
        var page = ((RadioButton)sender).Tag switch
        {
            "Today" => typeof(TodayPage),
            "Inbox" => typeof(InboxPage),
            "Organize" => typeof(OrganizePage),
            _ => null,
        };
        if (page is not null && Pages.CurrentSourcePageType != page) Pages.Navigate(page, new PageArgs(Host, settings, this));
    }

    // Up and Down move between the rail entries and select the one reached, as the navigation pane did.
    void OnRailKey(object sender, KeyRoutedEventArgs e)
    {
        var step = e.Key switch { VirtualKey.Up => -1, VirtualKey.Down => 1, _ => 0 };
        if (step == 0 || e.OriginalSource is not RadioButton from) return;
        var next = Rail.Children.IndexOf(from) + step;
        if (next < 0 || next >= Rail.Children.Count) return;
        var item = (RadioButton)Rail.Children[next];
        item.IsChecked = true;
        item.Focus(FocusState.Keyboard);
        e.Handled = true;
    }

    void OnOpenSettings(object sender, RoutedEventArgs e) => OpenSettings();

    void OnNewMail(object sender, RoutedEventArgs e) => NewMail();

    void OnOpenOutbox(object sender, RoutedEventArgs e) => OutboxWindow.Show(Host, settings);

    // Which account the message is from is picked in the window; the first one is the start.
    internal async void NewMail()
    {
        try
        {
            var accounts = await Host.Read(core => core.Accounts());
            if (accounts.Length > 0) ComposeWindow.Open(Host, settings, ComposeRequest.NewMail(accounts[0].Id));
        }
        catch (Exception)
        {
            // Nothing opens; New mail can be pressed again.
        }
    }

    void OpenSettings()
    {
        if (settingsWindow is null)
        {
            settingsWindow = new SettingsWindow(Host, settings, OpenOrganize);
            settingsWindow.Closed += (_, _) => settingsWindow = null;
        }
        settingsWindow.Activate();
    }

    // Version 2 marks layouts saved by DPI-aware builds (ci/m4-dpi); sizes saved before were in other
    // units and are left out.
    const int LayoutVersion = 2;

    void OpenOrganize()
    {
        Rail.Children.OfType<RadioButton>().First(i => i.Tag as string == "Organize").IsChecked = true;
        BringForward();
    }

    void RestoreLayout()
    {
        var width = settings.Get(LocalKeys.WindowWidth, 0);
        var height = settings.Get(LocalKeys.WindowHeight, 0);
        if (width > 0 && height > 0 && settings.Get(LocalKeys.WindowLayout, 0) == LayoutVersion)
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
        settings.Set(LocalKeys.WindowLayout, LayoutVersion);
        settings.Set(LocalKeys.WindowX, AppWindow.Position.X);
        settings.Set(LocalKeys.WindowY, AppWindow.Position.Y);
        settings.Set(LocalKeys.WindowWidth, AppWindow.Size.Width);
        settings.Set(LocalKeys.WindowHeight, AppWindow.Size.Height);
    }
}
