using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace LazyMail;

sealed class AboutSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsAbout")
{
    // The privacy page's address is provisional until the site has it.
    const string PrivacyPage = "https://alazy.ai/privacy.html";
    const string Website = "https://alazy.ai";

    protected override Task Fill(StackPanel into)
    {
        var version = new TextBlock { Text = LazymailCoreMethods.CoreVersion(), IsTextSelectionEnabled = true };
        AutomationProperties.SetAutomationId(version, "CoreVersion");
        AutomationProperties.SetName(version, version.Text);
        var heading = Heading("AboutName");
        heading.Margin = new Thickness(0);
        into.Children.Add(heading);
        into.Children.Add(Row(Line(Strings.Get("AboutVersion")), version));
        into.Children.Add(Line(Strings.Get("AboutPublisher")));
        into.Children.Add(Link(ReportMail.To, $"mailto:{ReportMail.To}"));
        into.Children.Add(Link("alazy.ai", Website));
        into.Children.Add(Link(Strings.Get("AboutPrivacy"), PrivacyPage));
        var notices = new HyperlinkButton { Content = Strings.Get("AboutNotices"), Padding = new Thickness(0) };
        AutomationProperties.SetName(notices, notices.Content.ToString());
        notices.Click += async (_, _) => await OpenNotices();
        into.Children.Add(notices);
        into.Children.Add(Heading("AboutReport"));
        into.Children.Add(Note(Strings.Get("AboutReportBody")));
        into.Children.Add(Act("AboutReportButton", Report));
        return Task.CompletedTask;
    }

    static HyperlinkButton Link(string text, string address)
    {
        var link = new HyperlinkButton { Content = text, NavigateUri = new Uri(address), Padding = new Thickness(0) };
        AutomationProperties.SetName(link, text);
        return link;
    }

    static async Task OpenNotices()
    {
        var file = Path.Combine(AppContext.BaseDirectory, "THIRD-PARTY-NOTICES.txt");
        if (File.Exists(file)) await Launcher.LaunchFileAsync(await Windows.Storage.StorageFile.GetFileFromPathAsync(file));
    }

    // The log is shown as it will be sent, so the person reads it before anything leaves this PC.
    async Task Report()
    {
        var log = await Host.Read(c => c.DiagnosticLog());
        var version = LazymailCoreMethods.CoreVersion();
        var shown = new TextBox
        {
            Text = ReportMail.Text(version, log),
            IsReadOnly = true,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            MinWidth = 520,
            MaxHeight = 280,
        };
        AutomationProperties.SetName(shown, Strings.Get("ReportLogName"));
        var dialog = new ContentDialog
        {
            XamlRoot = Root,
            RequestedTheme = Appearance.ThemeOf(Root),
            Title = Strings.Get("AboutReportButton"),
            Content = new StackPanel { Spacing = 8, Children = { Line(Strings.Get("ReportBody")), shown } },
            PrimaryButtonText = Strings.Get("ReportWrite"),
            SecondaryButtonText = Strings.Get("ReportCopy"),
            CloseButtonText = Strings.Get("Close"),
            DefaultButton = ContentDialogButton.Close,
        };
        dialog.SecondaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            var data = new DataPackage();
            data.SetText(shown.Text);
            Clipboard.SetContent(data);
        };
        if (await Show(dialog) != ContentDialogResult.Primary) return;
        var (address, _) = ReportMail.Mailto(version, Strings.Get("ReportSubject"), log);
        await Launcher.LaunchUriAsync(address);
    }
}
