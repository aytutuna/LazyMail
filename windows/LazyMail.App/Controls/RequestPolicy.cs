using System.Text.RegularExpressions;

namespace LazyMail;

// A remote image source the person allowed for one email: scheme, host and port.
readonly record struct ImageSource(string Scheme, string Host, int Port)
{
    static readonly Regex DnsName = new(@"^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$");

    static readonly Regex Ipv6Chars = new(@"^[0-9a-f:.]+$");

    // https for any host, http only for this PC.
    public static ImageSource? From(string? url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) || uri.UserInfo.Length > 0 || uri.Port == 0) return null;
        var scheme = uri.Scheme;
        if (scheme != Uri.UriSchemeHttps && scheme != Uri.UriSchemeHttp) return null;
        string host;
        switch (uri.HostNameType)
        {
            case UriHostNameType.Dns:
                host = uri.IdnHost;
                if (host.Length > 253 || !DnsName.IsMatch(host)) return null;
                break;
            case UriHostNameType.IPv4:
                host = uri.Host;
                break;
            case UriHostNameType.IPv6:
                var literal = uri.IdnHost.Trim('[', ']');
                if (!Ipv6Chars.IsMatch(literal)) return null;
                host = "[" + literal + "]";
                break;
            default:
                return null;
        }
        if (scheme == Uri.UriSchemeHttp && host is not ("127.0.0.1" or "[::1]" or "localhost")) return null;
        return new ImageSource(scheme, host, uri.Port);
    }

    public bool Matches(Uri uri) =>
        uri.Scheme == Scheme && string.Equals(uri.IdnHost, Host.Trim('[', ']'), StringComparison.OrdinalIgnoreCase) && uri.Port == Port;

    public override string ToString()
    {
        var isDefault = Port == (Scheme == Uri.UriSchemeHttps ? 443 : 80);
        return $"{Scheme}://{Host}" + (isDefault ? "" : $":{Port}");
    }
}

// The kinds of request the web view reports, named as WebView2 names them.
public enum RequestContext { Other, Document, Stylesheet, Image, Media, Font, Script, XmlHttpRequest, Fetch, TextTrack, EventSource, Websocket, Manifest, SignedExchange, Ping, CspViolationReport }

// The image sources an email asks for, found in its markup and CSS. This reads every web address
// in the text (protocol-relative ones too), which also takes in ones that are only shown as text; that does no harm, because a
// source only ever lets that host answer image requests.
static partial class ImageUrls
{
    [GeneratedRegex(@"(?:https?:|(?<![\w/:.-]))//[^\s""'<>()\\]+", RegexOptions.IgnoreCase)]
    private static partial Regex Address();

    // A protocol-relative address is https, as it is for the web view.
    public static IEnumerable<string> Find(string html) =>
        Address().Matches(html).Select(m => m.Value.StartsWith("//") ? "https:" + m.Value : m.Value);
}

// What a web view may fetch and how its pages are served. The app's own view (the editor) loads
// its files from one host and nothing remote. A mail view shows one email from memory at /m/<n>,
// may fetch the images the person allowed for it and nothing else, and meets its links as
// navigations to /l/<m>/<n>: the n-th link of email number m.
sealed class RequestPolicy
{
    public const string AppHost = "app.alazy.invalid";
    public const string MailHost = "mail.alazy.invalid";

    readonly string host;
    ImageSource[] allowed = [];
    string document = "";
    string links = "/l/";

    RequestPolicy(string host) => this.host = host;

    public static RequestPolicy ForApp() => new(AppHost);

    public static RequestPolicy ForMail() => new(MailHost);

    public IReadOnlyList<ImageSource> Allowed => allowed;

    // Starts the email with this number and the remote image addresses the person allowed for
    // it, and returns the address it is served at.
    public Uri Open(int id, IEnumerable<string> imageUrls)
    {
        allowed = imageUrls.Select(ImageSource.From).OfType<ImageSource>().Distinct().ToArray();
        document = $"/m/{id}";
        links = $"/l/{id}/";
        return new Uri($"https://{MailHost}{document}");
    }

    public bool IsOwn(Uri uri) =>
        uri.Scheme == Uri.UriSchemeHttps && string.Equals(uri.Host, host, StringComparison.OrdinalIgnoreCase);

    // Remote sources are for images only. The app's files load in any context; a mail view
    // loads only the email it was opened with.
    public bool Permits(Uri uri, RequestContext context)
    {
        if (IsOwn(uri))
            return host == AppHost || (context == RequestContext.Document && uri.AbsolutePath == document);
        return context == RequestContext.Image && allowed.Any(s => s.Matches(uri));
    }

    // A navigation to /l/<m>/<n> is the person following the n-th link of the email now open, as
    // long as m is its number; a link of any other email is nothing.
    public int? LinkIndex(Uri uri)
    {
        if (host != MailHost || document.Length == 0 || !IsOwn(uri) || !uri.AbsolutePath.StartsWith(links)) return null;
        var digits = uri.AbsolutePath[links.Length..];
        return digits.Length is > 0 and < 7 && digits.All(char.IsAsciiDigit) ? int.Parse(digits) : null;
    }

    // Only the top frame of our own page may talk to the host. Frames inside it report to
    // their own CoreWebView2Frame, and the source of those is never the virtual host.
    public bool AcceptsMessage(string? source) =>
        Uri.TryCreate(source, UriKind.Absolute, out var uri) && IsOwn(uri);

    public string Headers(string contentType, bool withPolicy = true)
    {
        var headers = $"Content-Type: {contentType}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n";
        if (withPolicy && contentType.StartsWith("text/html"))
            headers += $"Content-Security-Policy: {HeaderPolicy()}\r\n";
        if (host == MailHost)
            headers += "Referrer-Policy: no-referrer\r\nX-DNS-Prefetch-Control: off\r\n";
        return headers;
    }

    public string HeaderPolicy()
    {
        if (host == AppHost)
            return "default-src 'none'; script-src 'self'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-src 'none'";
        var images = string.Concat(allowed.Select(s => " " + s));
        return $"default-src 'none'; img-src cid: data:{images}; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-src 'none'";
    }
}
