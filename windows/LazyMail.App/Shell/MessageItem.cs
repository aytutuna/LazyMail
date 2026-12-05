using System.Globalization;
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
    readonly Window owner;
    readonly Button header = new() { HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0), Padding = new Thickness(0, 10, 0, 10) };
    readonly TextBlock line = new() { FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis };
    // The files are added before the email, so a search through the tree finds them before it enters the web view and loses its way; the rows still show them below it.
    readonly Grid body = new() { Visibility = Visibility.Collapsed, Padding = new Thickness(0, 0, 0, 12), RowDefinitions = { new() { Height = GridLength.Auto }, new() { Height = GridLength.Auto }, new() { Height = GridLength.Auto }, new() { Height = GridLength.Auto }, new() { Height = GridLength.Auto } } };
    readonly StackPanel files = new() { Spacing = 6 };
    readonly TextBlock failure = new() { Visibility = Visibility.Collapsed };
    readonly OneShotTimer reading = new();
    MailView? view;
    int load;

    public MessageItem(CoreHost host, string accountId, MessageSummary summary, Window owner)
    {
        this.host = host;
        this.accountId = accountId;
        this.owner = owner;
        Summary = summary;
        Unread = !summary.Flags.Seen;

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
        var text = new StackPanel { Children = { new ClipGrid { Children = { name } }, new ClipGrid { Children = { line } } } };
        var row = new Grid { ColumnSpacing = 12, Children = { avatar, text, when } };
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(text, 1);
        Grid.SetColumn(when, 2);
        header.Content = row;
        header.Click += async (_, _) => await Toggle();
        AutomationProperties.SetName(header, string.Format(Strings.Get("MessageHeaderName"), $"{sender} <{summary.FromAddr}>", line.Text));
        AutomationProperties.SetAutomationId(header, "MessageHeader");
        failure.Text = Strings.Get("MessageLoadFailed");

        Grid.SetRow(failure, 3);
        Grid.SetRow(files, 4);
        failure.Margin = new Thickness(0, 8, 0, 0);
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

    // Not read yet, as far as this view knows.
    public bool Unread { get; private set; }

    public void SetRead() => Unread = false;

    // An older message of the same conversation is unread, which opening the conversation also marks read.
    public bool ThreadUnread { get; set; }

    // Raised on the UI thread when a link of the message was followed.
    public event Action<LinkDecision>? LinkRequested;

    // The message has been shown long enough to count as read.
    public event Action? Seen;

    public event Action<string>? Status;

    public void FocusHeader() => header.Focus(FocusState.Keyboard);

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
            var (message, html, blockLate) = await host.Read(c =>
            {
                var strict = BlockLate(c);
                return (c.Message(accountId, Summary.Id), c.MessageHtml(accountId, Summary.Id, false, strict), strict);
            });
            if (!Expanded || mine != load) return;
            failure.Visibility = Visibility.Collapsed;
            ShowFiles(message, html.InlineAttachments);
            view = new MailView { AllowedContent = async () => ToContent(await host.Read(c => c.MessageHtml(accountId, Summary.Id, true, blockLate)), blockLate) };
            view.LinkRequested += d => LinkRequested?.Invoke(d);
            var secondary = (Brush)Application.Current.Resources["AlazyTextSecondary"];
            var fromLine = new TextBlock
            {
                Text = string.Format(Strings.Get("MessageFrom"), MailRow.Name(Summary.FromName, Summary.FromAddr), Summary.FromAddr),
                FontSize = 12,
                Foreground = secondary,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };
            var toLine = new TextBlock
            {
                Text = string.Format(Strings.Get("MessageTo"), message.To),
                FontSize = 12,
                Foreground = secondary,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };
            body.Children.Add(new StackPanel { Children = { new ClipGrid { Children = { fromLine } }, new ClipGrid { Children = { toLine } } } });
            if (html.Shortened)
            {
                var shortened = new TextBlock
                {
                    Text = Strings.Get("MessageShortened"),
                    FontSize = 12,
                    TextWrapping = TextWrapping.Wrap,
                    Foreground = (Brush)Application.Current.Resources["AlazyTextSecondary"],
                };
                Grid.SetRow(shortened, 1);
                shortened.Margin = new Thickness(0, 8, 0, 0);
                body.Children.Add(shortened);
            }
            Grid.SetRow(view, 2);
            view.Margin = new Thickness(0, 8, 0, 0);
            body.Children.Add(view);
            await view.Show(ToContent(html, blockLate));
            if (Expanded && mine == load) await StartReadingOnce();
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
        while (body.Children.Count > 2) body.Children.RemoveAt(2);
        files.Children.Clear();
        files.Margin = new Thickness(0);
        line.Visibility = Visibility.Visible;
        body.Visibility = Visibility.Collapsed;
    }

    // The email as the view wants it. A message with no HTML part comes from the core as its text in HTML, with links.
    internal static MailContent ToContent(MessageHtml html, bool blockLate)
    {
        var page = html.Html ?? "";
        var links = html.Links.Select(l => new MailLink(l.Url, l.Text, l.Mismatch)).ToList();
        return new MailContent(page, links, (int)html.RemoteImages, html.OwnColours, html.ImageAddresses, (int)html.Trackers, blockLate);
    }

    // The strict reading of the synced Privacy setting; off while the settings cannot be read.
    static bool BlockLate(Core core)
    {
        try
        {
            return core.BlockLazyImagesOn();
        }
        catch (Exception)
        {
            return false;
        }
    }

    void ShowFiles(MessageDetail message, IReadOnlyCollection<long> inline)
    {
        files.Children.Clear();
        // Only a picture the email shows inside itself is left out; any other is offered as a file.
        foreach (var a in message.Attachments.Where(a => !inline.Contains(a.Id)))
        {
            var shown = AttachmentFile.CleanName(a.Filename);
            var button = new Button
            {
                Style = (Style)Application.Current.Resources["AlazyQuietButton"],
                Content = new TextBlock { Text = $"{shown}  {AttachmentFile.SizeText(a.Size)}" },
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
        files.Margin = new Thickness(0, files.Children.Count > 0 ? 8 : 0, 0, 0);
    }

    // The email is on the screen by now; when the setting cannot be read it just stays unread.
    async Task StartReadingOnce()
    {
        try
        {
            await StartReading();
        }
        catch (Exception)
        {
        }
    }

    // Marked read once it has been on the screen for a second, or at once, or never: the Mail setting.
    async Task StartReading()
    {
        if (!Unread && !ThreadUnread) return;
        switch (MailPrefs.MarkRead(await host.SyncedValues()))
        {
            case LazyMail.MarkRead.Never:
                return;
            case LazyMail.MarkRead.Now:
                MarkRead();
                return;
            default:
                reading.Start(TimeSpan.FromSeconds(1), MarkRead);
                return;
        }
    }

    void MarkRead()
    {
        if (!(Unread || ThreadUnread) || !Expanded) return;
        Seen?.Invoke();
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
