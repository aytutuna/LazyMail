namespace LazyMail;

// The fields of a mailto: address a person followed; other headers (attach, from, ...) are ignored.
sealed record MailtoLink(string To, string Cc, string Bcc, string Subject, string Body)
{
    public static MailtoLink Parse(Uri uri)
    {
        // Uri splits a mailto: address into user and host and drops its own path, so the text is read as written.
        var text = uri.OriginalString.Trim()["mailto:".Length..];
        var query = text.IndexOf('?');
        string to = Decode(query < 0 ? text : text[..query]), cc = "", bcc = "", subject = "", body = "";
        foreach (var pair in (query < 0 ? "" : text[(query + 1)..]).Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            var at = pair.IndexOf('=');
            if (at < 0) continue;
            var name = pair[..at].ToLowerInvariant();
            var value = name == "body" ? Uri.UnescapeDataString(pair[(at + 1)..]) : Decode(pair[(at + 1)..]);
            switch (name)
            {
                case "to": to = to.Length > 0 ? to + ", " + value : value; break;
                case "cc": cc = value; break;
                case "bcc": bcc = value; break;
                case "subject": subject = value; break;
                case "body": body = value; break;
            }
        }
        return new MailtoLink(to, cc, bcc, subject, body);
    }

    // A header may not carry a line break into the message; the body keeps its own.
    static string Decode(string text) =>
        Uri.UnescapeDataString(text).Replace("\r", " ").Replace("\n", " ").Trim();
}
