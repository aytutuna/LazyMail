using System.Globalization;
using uniffi.lazymail_core;

namespace LazyMail;

// One line of the message list: a conversation, or a single message when the list is set to show those.
sealed record MailRow(
    string AccountId,
    long ThreadId,
    long MessageId,
    bool Single,
    string Sender,
    string Initials,
    string Subject,
    string Preview,
    DateTimeOffset Date,
    int Count,
    int Unread,
    bool Flagged,
    bool HasFiles)
{
    // What a screen reader says for the row, and what a UI test finds it by.
    public override string ToString() =>
        $"{(Unread > 0 ? Strings.Get("RowUnread") : "")}{Sender}{(Count > 1 ? string.Format(Strings.Get("RowCount"), Count) : "")}, {Subject}, {Preview}{(Flagged ? Strings.Get("RowFlagged") : "")}";

    // What makes a row the same row when the list is brought up to date.
    public (string, bool, long) Key => (AccountId, Single, Single ? MessageId : ThreadId);

    public static MailRow Of(string accountId, ThreadSummary t)
    {
        var newest = t.Newest;
        var names = t.Participants.Select(p => Name(p.Name, p.Addr)).ToList();
        return new MailRow(
            accountId,
            t.ThreadId,
            newest.Id,
            false,
            names.Count > 0 ? Names(names) : Name(newest.FromName, newest.FromAddr),
            InitialsOf(Name(newest.FromName, newest.FromAddr)),
            newest.Subject,
            OneLine(newest.Snippet),
            DateTimeOffset.FromUnixTimeSeconds(newest.Date),
            (int)t.Messages,
            (int)t.Unread,
            newest.Flags.Flagged,
            t.HasAttachments);
    }

    public static MailRow Of(string accountId, MessageSummary m) => new(
        accountId,
        m.ThreadId,
        m.Id,
        true,
        Name(m.FromName, m.FromAddr),
        InitialsOf(Name(m.FromName, m.FromAddr)),
        m.Subject,
        OneLine(m.Snippet),
        DateTimeOffset.FromUnixTimeSeconds(m.Date),
        1,
        m.Flags.Seen ? 0 : 1,
        m.Flags.Flagged,
        m.HasAttachments);

    public static string Name(string name, string address)
    {
        if (name.Trim().Length > 0) return name.Trim();
        var at = address.IndexOf('@');
        return at > 0 ? address[..at] : address;
    }

    // "Priya, Jordan" for a conversation of two; more are counted.
    static string Names(List<string> names) =>
        names.Count <= 3 ? string.Join(", ", names) : string.Join(", ", names.Take(2)) + $" +{names.Count - 2}";

    public static string InitialsOf(string name)
    {
        var words = name.Split([' ', '.', '-', '_'], StringSplitOptions.RemoveEmptyEntries);
        var letters = words.Length switch
        {
            0 => "",
            1 => First(words[0]),
            _ => First(words[0]) + First(words[^1]),
        };
        return letters.ToUpper(CultureInfo.CurrentCulture);
    }

    // One text element, so a letter with marks or an emoji is not cut in half.
    static string First(string word) => new StringInfo(word).SubstringByTextElements(0, 1);

    static string OneLine(string text) => string.Join(' ', text.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));

    // Today shows the time, yesterday the word, the rest of the week the day, then the date.
    public static string TimeText(DateTimeOffset date, DateTimeOffset now, string yesterday, CultureInfo culture)
    {
        var day = date.ToLocalTime().Date;
        var today = now.ToLocalTime().Date;
        if (day == today) return date.ToLocalTime().ToString("t", culture);
        if (day == today.AddDays(-1)) return yesterday;
        if (day > today.AddDays(-7) && day < today) return day.ToString("ddd", culture);
        return day.ToString(day.Year == today.Year ? "m" : "d", culture);
    }
}
