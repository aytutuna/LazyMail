using System.Globalization;
using System.Net;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using uniffi.lazymail_core;

namespace LazyMail;

// One message of a conversation: a line with who and when, and when it is opened the message
// itself in its own web view with the attachments below it.
sealed class MessageItem : UserControl
{
    readonly CoreHost host;
    readonly string accountId;
    readonly LocalSettings settings;
    readonly Window owner;
    readonly Button header = new() { HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0), Padding = new Thickness(0, 10, 0, 10) };
    readonly TextBlock line = new() { FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis };
    readonly StackPanel body = new() { Visibility = Visibility.Collapsed, Spacing = 8, Padding = new Thickness(0, 0, 0, 12) };
    readonly StackPanel files = new() { Spacing = 6 };
    readonly TextBlock failure = new() { Visibility = Visibility.Collapsed };
    readonly OneShotTimer reading = new();
    MailView? view;
    int load;
    bool unread;

    public MessageItem(CoreHost host, string accountId, MessageSummary summary, LocalSettings settings, Window owner)
    {
        this.host = host;
        this.accountId = accountId;
        this.settings = settings;
        this.owner = owner;
        Summary = summary;
        unread = !summary.Flags.Seen;

        var secondary = (Brush)Application.Current.Resources["AlazyTextSecondary"];
        var sender = MailRow.Name(summary.FromName, summary.FromAddr);
        var name = new TextBlock { Text = sender, FontSize = 14, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis };
        line.Text = summary.Snippet.Trim();
        line.Foreground = secondary;
        var when = new TextBlock
        {
            Text = MailRow.TimeText(DateTimeOffset.FromUnixTimeSeconds(summary.Date), DateTimeOffset.Now, Strings.Get("ListYesterday"), CultureInfo.CurrentCulture),
            FontSize = 12,
            VerticalAlignment = VerticalAlignment.Top,
            Foreground = secondary,
        };

        var avatar = new ContentControl { Style = (Style)Application.Current.Resources["AlazyAvatar"], Content = MailRow.InitialsOf(sender), VerticalAlignment = VerticalAlignment.Top };
        var text = new StackPanel { Children = { name, line } };
        var row = new Grid { ColumnSpacing = 12, Children = { avatar, text, when } };
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(text, 1);
        Grid.SetColumn(when, 2);
        header.Content = row;
        header.Click += async (_, _) => await Toggle();
        AutomationProperties.SetName(header, string.Format(Strings.Get("MessageHeaderName"), sender, line.Text));
        AutomationProperties.SetAutomationId(header, "MessageHeader");
        failure.Text = Strings.Get("MessageLoadFailed");

        body.Children.Add(failure);
        body.Children.Add(files);
        Content = new Border
        {
            BorderBrush = (Brush)Application.Current.Resources["AlazyLine"],
            BorderThickness = new Thickness(0, 1, 0, 0),
            Child = new StackPanel { Children = { header, body } },
        };
        Unloaded += (_, _) => Collapse();
    }

    public MessageSummary Summary { get; }

    public bool Expanded { get; private set; }

    // Raised on the UI thread when a link of the message was followed.
    public event Action<LinkDecision>? LinkRequested;

    // The message has been shown long enough to count as read.
    public event Action<MessageSummary>? Seen;

    public event Action<string>? Status;

    Task Toggle()
    {
        if (Expanded)
        {
            Collapse();
            return Task.CompletedTask;
        }
        return Expand();
    }

    public async Task Expand()
    {
        if (Expanded) return;
        Expanded = true;
        var mine = ++load;
        line.Visibility = Visibility.Collapsed;
        body.Visibility = Visibility.Visible;
        try
        {
            var (message, html) = await host.Read(c => (c.Message(accountId, Summary.Id), c.MessageHtml(accountId, Summary.Id)));
            if (!Expanded || mine != load) return;
            failure.Visibility = Visibility.Collapsed;
            ShowFiles(message);
            view = new MailView();
            view.LinkRequested += d => LinkRequested?.Invoke(d);
            var to = new TextBlock
            {
                Text = string.Format(Strings.Get("MessageTo"), message.To),
                FontSize = 12,
                Foreground = (Brush)Application.Current.Resources["AlazyTextSecondary"],
                TextTrimming = TextTrimming.CharacterEllipsis,
            };
            body.Children.Insert(0, to);
            body.Children.Insert(1, view);
            await view.Show(ToContent(html));
            if (Expanded && mine == load) StartReading();
        }
        catch (Exception)
        {
            if (Expanded && mine == load) failure.Visibility = Visibility.Visible;
        }
    }

    public void Collapse()
    {
        if (!Expanded) return;
        Expanded = false;
        load++;
        reading.Stop();
        if (view is not null)
        {
            body.Children.Remove(view);
            view.Close();
            view = null;
        }
        // What is left is the failure line and the files; the address line goes with the view.
        while (body.Children.Count > 2) body.Children.RemoveAt(0);
        files.Children.Clear();
        line.Visibility = Visibility.Visible;
        body.Visibility = Visibility.Collapsed;
    }

    // The email as the view wants it. A message with no HTML part is shown as its text, with its line breaks.
    internal static MailContent ToContent(MessageHtml html)
    {
        var page = html.Html ?? $"<div style=\"white-space:pre-wrap;font-family:Segoe UI\">{WebUtility.HtmlEncode(html.Text)}</div>";
        var links = html.Links.Select(l => new MailLink(l.Url, l.Text, l.Mismatch)).ToList();
        return new MailContent(page, links, (int)html.RemoteImages, html.OwnColours);
    }

    void ShowFiles(MessageDetail message)
    {
        files.Children.Clear();
        // Pictures that belong to the email's own layout are shown in it, not offered as files.
        foreach (var a in message.Attachments.Where(a => !(a.ContentId is not null && a.Mime.StartsWith("image/", StringComparison.OrdinalIgnoreCase))))
        {
            var shown = AttachmentFile.CleanName(a.Filename);
            var button = new Button
            {
                Style = (Style)Application.Current.Resources["AlazyQuietButton"],
                Content = new TextBlock { Text = $"{shown}  {Size(a.Size)}" },
            };
            AutomationProperties.SetName(button, string.Format(Strings.Get("AttachmentSave"), shown));
            AutomationProperties.SetAutomationId(button, "AttachmentSave");
            button.Click += async (_, _) =>
            {
                var said = await AttachmentSaver.Save(owner, XamlRoot, host, accountId, Summary.Id, a);
                if (said.Length > 0) Status?.Invoke(said);
            };
            files.Children.Add(button);
        }
    }

    static string Size(uint bytes) => bytes switch
    {
        < 1024 => $"{bytes} B",
        < 1024 * 1024 => $"{(bytes + 512) / 1024} KB",
        _ => $"{bytes / 1048576.0:0.#} MB",
    };

    // Marked read once it has been on the screen for a second, or at once, or never: a setting kept on this PC.
    void StartReading()
    {
        if (!unread) return;
        switch (settings.Get(LocalKeys.MarkRead, "delay"))
        {
            case "never":
                return;
            case "now":
                MarkRead();
                return;
            default:
                reading.Start(TimeSpan.FromSeconds(1), MarkRead);
                return;
        }
    }

    void MarkRead()
    {
        if (!unread || !Expanded) return;
        unread = false;
        Seen?.Invoke(Summary);
    }
}

// A timer that fires once and can be started again.
sealed class OneShotTimer
{
    DispatcherTimer? timer;

    public void Start(TimeSpan after, Action then)
    {
        Stop();
        var t = timer = new DispatcherTimer { Interval = after };
        t.Tick += (_, _) =>
        {
            t.Stop();
            then();
        };
        t.Start();
    }

    public void Stop()
    {
        timer?.Stop();
        timer = null;
    }
}
