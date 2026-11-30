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
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return null;
        var scheme = uri.Scheme;
        if (scheme != Uri.UriSchemeHttps && scheme != Uri.UriSchemeHttp) return null;
        string host;
        switch (uri.HostNameType)
        {
            case UriHostNameType.Dns:
                host = uri.IdnHost;
                if (!DnsName.IsMatch(host)) return null;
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

// What the web view may fetch: its own pages and the sources the person allowed for the email
// on screen. Also the policy header the viewer page is served with.
sealed class RequestPolicy
{
    public const string VirtualHost = "app.alazy.invalid";
    public const string ViewerPage = "viewer.html";

    ImageSource[] allowed = [];

    public IReadOnlyList<ImageSource> Allowed => allowed;

    public void Allow(IEnumerable<string> urls) =>
        allowed = urls.Select(ImageSource.From).OfType<ImageSource>().Distinct().ToArray();

    public bool IsOwn(Uri uri) =>
        uri.Scheme == Uri.UriSchemeHttps && string.Equals(uri.Host, VirtualHost, StringComparison.OrdinalIgnoreCase);

    public bool Allows(Uri uri) => IsOwn(uri) || allowed.Any(s => s.Matches(uri));

    // Remote sources are for images only; the page's own files load in any context.
    public bool Permits(Uri uri, RequestContext context) =>
        IsOwn(uri) || (context == RequestContext.Image && Allows(uri));

    // Only the top frame of our own page may talk to the host. Frames inside it report to
    // their own CoreWebView2Frame, and the source of those is never the virtual host.
    public bool AcceptsMessage(string? source) =>
        Uri.TryCreate(source, UriKind.Absolute, out var uri) && IsOwn(uri);

    public bool IsViewer(Uri uri) => IsOwn(uri) && uri.AbsolutePath == "/" + ViewerPage;

    public string HeaderPolicy()
    {
        var images = string.Concat(allowed.Select(s => " " + s));
        return $"default-src 'none'; script-src 'self'; img-src cid: data:{images}; style-src 'unsafe-inline'; frame-src about:";
    }
}
