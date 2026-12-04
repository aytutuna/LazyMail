using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// A conversation as a column of messages, the newest opened, with the subject above them.
sealed class ThreadView : UserControl
{
    readonly CoreHost host;
    readonly Window owner;
    readonly TextBlock subject = new() { Style = (Style)Application.Current.Resources["AlazyTitle"], FontSize = 20, TextWrapping = TextWrapping.Wrap };
    readonly TextBlock caption = new() { Style = (Style)Application.Current.Resources["AlazyCaption"], Margin = new Thickness(0, 0, 0, 12) };
    readonly StackPanel column = new() { MaxWidth = 680, HorizontalAlignment = HorizontalAlignment.Left };
    readonly ScrollViewer scroller = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Padding = new Thickness(32, 20, 32, 8) };
    readonly List<MessageItem> items = [];
    int opened;

    public ThreadView(CoreHost host, Window owner)
    {
        this.host = host;
        this.owner = owner;
        column.Children.Add(new ClipGrid { Children = { subject } });
        column.Children.Add(caption);
        scroller.Content = column;
        AutomationProperties.SetName(scroller, Strings.Get("ThreadName"));
        AutomationProperties.SetAutomationId(scroller, "ThreadView");
        Content = scroller;
    }

    // A followed link, for the page to ask about.
    public event Action<LinkDecision>? LinkRequested;

    // The conversation has been shown long enough to count as read: its messages that were unread.
    public event Action<MailRow, Place, IReadOnlyList<MessageSummary>>? Seen;

    public event Action<string>? Status;

    // Shows the conversation of a row as the list's view holds it, or only its message when the
    // list is of single messages.
    public async Task Open(MailRow row, Place place)
    {
        Clear();
        var mine = ++opened;
        subject.Text = row.Subject;
        caption.Text = "";
        List<MessageSummary> messages;
        try
        {
            messages = await RowMessages.In(host, row, place);
        }
        catch (Exception)
        {
            if (mine == opened) caption.Text = Strings.Get("MessageLoadFailed");
            return;
        }
        if (mine != opened) return;
        caption.Text = messages.Count == 1 ? Strings.Get("ThreadOne") : string.Format(Strings.Get("ThreadMany"), messages.Count);
        foreach (var m in messages)
        {
            var item = new MessageItem(host, row.AccountId, m, owner);
            item.LinkRequested += d => LinkRequested?.Invoke(d);
            item.Seen += () => MarkRead(row, place);
            item.Status += s => Status?.Invoke(s);
            items.Add(item);
            column.Children.Add(item);
        }
        if (items.Count > 0)
        {
            items[^1].ThreadUnread = items.Any(i => i.Unread);
            await items[^1].Expand();
        }
    }

    // Every message of the conversation that was unread counts as read, as the list shows it.
    void MarkRead(MailRow row, Place place)
    {
        var unread = items.Where(i => i.Unread).ToList();
        foreach (var item in unread) item.SetRead();
        if (unread.Count > 0) Seen?.Invoke(row, place, unread.Select(i => i.Summary).ToList());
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

    // Puts the keyboard on the first message line, where Tab goes on to the rest.
    public void FocusFirst()
    {
        if (items.Count > 0) items[0].FocusHeader();
    }
}
