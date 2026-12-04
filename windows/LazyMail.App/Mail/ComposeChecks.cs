namespace LazyMail;

enum SendWarningKind
{
    OutsideAddresses,
    MissingAttachment,
    TooLarge,
}

// `Detail` is the addresses outside the sender's domain, or the message size in megabytes; `Limit` is the server's limit in megabytes.
sealed record SendWarning(SendWarningKind Kind, string Detail, string Limit = "");

// The questions asked before a message goes out (section 11).
static class ComposeChecks
{
    // Addresses at these providers are everyone's, so a reply-all that leaves the sender's own domain
    // means nothing there.
    static readonly string[] SharedDomains =
    [
        "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com",
        "yahoo.com", "icloud.com", "me.com", "proton.me", "protonmail.com", "aol.com",
    ];

    // Words that say a file is meant to come with the message.
    static readonly System.Text.RegularExpressions.Regex Mentions = new(
        @"\b(attach(ed|ment|ments|ing)?|enclosed|enclosing)\b",
        System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled);

    // Base64 makes attachments a third larger on the wire, and the headers and body add a little.
    const long Overhead = 64 * 1024;

    public static IReadOnlyList<SendWarning> Check(
        ComposeKind kind,
        string own,
        IEnumerable<string> recipients,
        string typed,
        int attachments,
        long attachmentBytes,
        long bodyBytes,
        ulong? sizeLimit)
    {
        var found = new List<SendWarning>();
        var outside = kind == ComposeKind.ReplyAll ? Outside(own, recipients) : [];
        if (outside.Count > 0) found.Add(new(SendWarningKind.OutsideAddresses, string.Join(", ", outside)));
        if (attachments == 0 && Mentions.IsMatch(typed)) found.Add(new(SendWarningKind.MissingAttachment, ""));
        var size = attachmentBytes / 3 * 4 + bodyBytes + Overhead;
        if (sizeLimit is { } limit && limit > 0 && (ulong)size > limit)
            found.Add(new(SendWarningKind.TooLarge, Megabytes(size), Megabytes((long)limit)));
        return found;
    }

    public static IReadOnlyList<string> Outside(string own, IEnumerable<string> recipients)
    {
        var mine = MailAddresses.Domain(own);
        if (mine.Length == 0 || SharedDomains.Contains(mine)) return [];
        return recipients.Where(r => MailAddresses.Domain(r) is { Length: > 0 } d && d != mine).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
    }

    static string Megabytes(long bytes) => (bytes / (1024.0 * 1024.0)).ToString("0.#", System.Globalization.CultureInfo.CurrentCulture);
}
