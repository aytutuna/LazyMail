using uniffi.lazymail_core;

namespace LazyMail;

// Addresses as a person types them in To, Cc and Bcc: "Ann <ann@x.test>, bob@x.test".
static class MailAddresses
{
    public sealed record Parsed(IReadOnlyList<MailAddress> Addresses, IReadOnlyList<string> Invalid);

    public static Parsed Parse(string text)
    {
        var good = new List<MailAddress>();
        var bad = new List<string>();
        foreach (var part in Split(text))
        {
            var address = One(part);
            if (address is null) bad.Add(part);
            else good.Add(address);
        }
        return new(good, bad);
    }

    public static string Format(MailAddress a)
    {
        if (string.IsNullOrWhiteSpace(a.Name)) return a.Email;
        var name = a.Name.IndexOfAny(Specials) >= 0 ? $"\"{a.Name.Replace("\\", "\\\\").Replace("\"", "\\\"")}\"" : a.Name;
        return $"{name} <{a.Email}>";
    }

    public static string Format(IEnumerable<MailAddress> list) => string.Join(", ", list.Select(Format));

    // The part after the last @, lower case.
    public static string Domain(string email)
    {
        var at = email.LastIndexOf('@');
        return at < 0 ? "" : email[(at + 1)..].ToLowerInvariant();
    }

    public static bool Same(string a, string b) => string.Equals(a.Trim(), b.Trim(), StringComparison.OrdinalIgnoreCase);

    static readonly char[] Specials = ['"', ',', ';', '<', '>', '(', ')', ':', '\\', '@'];

    // Commas and semicolons separate addresses, except inside quotes or angle brackets.
    static IEnumerable<string> Split(string text)
    {
        var start = 0;
        var quoted = false;
        var angle = false;
        for (var i = 0; i < text.Length; i++)
        {
            var c = text[i];
            if (c == '\\' && quoted) i++;
            else if (c == '"') quoted = !quoted;
            else if (!quoted && c == '<') angle = true;
            else if (!quoted && c == '>') angle = false;
            else if (!quoted && !angle && (c == ',' || c == ';'))
            {
                if (text[start..i].Trim().Length > 0) yield return text[start..i].Trim();
                start = i + 1;
            }
        }
        if (text[start..].Trim().Length > 0) yield return text[start..].Trim();
    }

    static MailAddress? One(string part)
    {
        var open = part.LastIndexOf('<');
        if (open < 0) return Valid(part) ? new MailAddress(null, part) : null;
        var close = part.IndexOf('>', open);
        if (close != part.Length - 1) return null;
        var email = part[(open + 1)..close].Trim();
        if (!Valid(email)) return null;
        var name = Unquote(part[..open].Trim());
        return new MailAddress(name.Length > 0 ? name : null, email);
    }

    static string Unquote(string name)
    {
        if (name.Length < 2 || name[0] != '"' || name[^1] != '"') return name;
        var inner = name[1..^1];
        var sb = new System.Text.StringBuilder();
        for (var i = 0; i < inner.Length; i++)
        {
            if (inner[i] == '\\' && i + 1 < inner.Length) i++;
            sb.Append(inner[i]);
        }
        return sb.ToString();
    }

    // One @ with something on both sides and no spaces or characters that would end the address;
    // the core checks the rest when the message is built.
    static bool Valid(string email)
    {
        var at = email.IndexOf('@');
        if (at <= 0 || at != email.LastIndexOf('@') || at == email.Length - 1) return false;
        return email.IndexOfAny([' ', '\t', '<', '>', ',', ';', '"', '\r', '\n']) < 0 && !email.EndsWith('.');
    }
}
