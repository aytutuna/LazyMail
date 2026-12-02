using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// A conversation as a column of messages, the newest opened, with the subject above them.
sealed class ThreadView : UserControl
{
    readonly CoreHost host;
    readonly LocalSettings settings;
    readonly Window owner;
    readonly TextBlock subject = new() { Style = (Style)Application.Current.Resources["AlazyTitle"], FontSize = 20, TextWrapping = TextWrapping.Wrap };
    readonly TextBlock caption = new() { Style = (Style)Application.Current.Resources["AlazyCaption"], Margin = new Thickness(0, 0, 0, 12) };
    readonly StackPanel column = new() { MaxWidth = 680, HorizontalAlignment = HorizontalAlignment.Left };
    readonly ScrollViewer scroller = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new Thickness(32, 20, 32, 8) };
    readonly List<MessageItem> items = [];
    int opened;

    public ThreadView(CoreHost host, LocalSettings settings, Window owner)
    {
        this.host = host;
        this.settings = settings;
        this.owner = owner;
        column.Children.Add(subject);
        column.Children.Add(caption);
        scroller.Content = column;
        AutomationProperties.SetName(scroller, Strings.Get("ThreadName"));
        AutomationProperties.SetAutomationId(scroller, "ThreadView");
        Content = scroller;
    }

    // A followed link, for the page to ask about.
    public event Action<LinkDecision>? LinkRequested;

    // A message that has been shown long enough to count as read.
    public event Action<string, MessageSummary>? Seen;

    public event Action<string>? Status;

    // Shows the conversation of a row, or only its message when the list is of single messages.
    public async Task Open(MailRow row)
    {
        Clear();
        var mine = ++opened;
        subject.Text = row.Subject;
        caption.Text = "";
        MessageSummary[] messages;
        try
        {
            messages = row.Single
                ? [await host.Read(c => c.Message(row.AccountId, row.MessageId).Summary)]
                : await host.Read(c => c.ThreadMessages(row.AccountId, row.ThreadId));
        }
        catch (Exception)
        {
            if (mine == opened) caption.Text = Strings.Get("MessageLoadFailed");
            return;
        }
        if (mine != opened) return;
        caption.Text = messages.Length == 1 ? Strings.Get("ThreadOne") : string.Format(Strings.Get("ThreadMany"), messages.Length);
        foreach (var m in messages)
        {
            var item = new MessageItem(host, row.AccountId, m, settings, owner);
            item.LinkRequested += d => LinkRequested?.Invoke(d);
            item.Seen += s => Seen?.Invoke(row.AccountId, s);
            item.Status += s => Status?.Invoke(s);
            items.Add(item);
            column.Children.Add(item);
        }
        if (items.Count > 0) await items[^1].Expand();
    }

    // Leaves nothing behind: each message gives its web view back.
    public void Clear()
    {
        opened++;
        foreach (var item in items)
        {
            item.Collapse();
            column.Children.Remove(item);
        }
        items.Clear();
        subject.Text = "";
        caption.Text = "";
    }

    internal IReadOnlyList<MessageItem> Items => items;
}
