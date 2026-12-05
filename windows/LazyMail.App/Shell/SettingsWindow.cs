using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Graphics;

namespace LazyMail;

// One Settings window for the whole app: the sections are listed on the left, General first.
sealed class SettingsWindow : Window
{
    readonly SettingsContext ctx;
    readonly Border page = new();
    readonly NavigationView nav = new()
    {
        IsSettingsVisible = false,
        IsBackButtonVisible = NavigationViewBackButtonVisible.Collapsed,
        PaneDisplayMode = NavigationViewPaneDisplayMode.Left,
        OpenPaneLength = 200,
    };

    public void Select(string tag) => nav.SelectedItem = nav.MenuItems.OfType<NavigationViewItem>().First(i => (string)i.Tag == tag);

    public SettingsWindow(CoreHost host, LocalSettings local, Action openOrganize)
    {
        ctx = new SettingsContext(host, local, this, openOrganize);
        Title = Strings.Get("SettingsTitle");
        AppWindow.Resize(new SizeInt32(960, 720));

        (string Tag, string Name, Func<SettingsSection> Make)[] sections =
        [
            ("General", "SettingsGeneral", () => new GeneralSection(ctx)),
            ("Accounts", "SettingsAccounts", () => new AccountsSection(ctx)),
            ("Devices", "SettingsDevices", () => new DevicesSection(ctx)),
            ("Ai", "SettingsAi", () => new AiSection(ctx)),
            ("Organize", "SettingsOrganize", () => new OrganizeSection(ctx)),
            ("Mail", "SettingsMail", () => new MailSection(ctx)),
            ("Notifications", "SettingsNotifications", () => new NotificationsSection(ctx)),
            ("Privacy", "SettingsPrivacy", () => new PrivacySection(ctx)),
            ("About", "SettingsAbout", () => new AboutSection(ctx)),
        ];
        foreach (var (tag, name, _) in sections)
        {
            var item = new NavigationViewItem { Content = Strings.Get(name), Tag = tag };
            AutomationProperties.SetName(item, Strings.Get(name));
            nav.MenuItems.Add(item);
        }
        nav.SelectionChanged += (_, e) =>
        {
            var tag = (e.SelectedItem as NavigationViewItem)?.Tag as string;
            page.Child = sections.FirstOrDefault(s => s.Tag == tag).Make?.Invoke();
        };
        nav.Content = page;
        Content = nav;
        Appearance.Register(this, local);
        nav.SelectedItem = nav.MenuItems[0];
        Closed += (_, _) => (page.Child as SettingsSection)?.Detach();
    }
}
