namespace LazyMail;

enum LinkKind
{
    Refused,
    Web,
    Compose,
}

readonly record struct LinkDecision(LinkKind Kind, Uri? Uri);

static class LinkPolicy
{
    // Only web addresses are opened, and only after the person has seen where they lead.
    // Everything else, file:, ms-msdt:, search-ms:, javascript:, data: and the rest, is dropped.
    public static LinkDecision Decide(string? url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return new(LinkKind.Refused, null);
        if (uri.Scheme == Uri.UriSchemeHttp || uri.Scheme == Uri.UriSchemeHttps)
            return uri.Host.Length > 0 ? new(LinkKind.Web, uri) : new(LinkKind.Refused, null);
        if (uri.Scheme == Uri.UriSchemeMailto) return new(LinkKind.Compose, uri);
        return new(LinkKind.Refused, null);
    }
}
