using System.Globalization;

namespace LazyMail;

// A link of an email: the real address, the text it is shown with, and whether that text names
// a different site than the address does.
sealed record MailLink(string Address, string Text, bool Mismatch = false);

// An email as the plain inputs the view needs: the cleaned HTML, its links (the HTML points at
// /l/<n> for the n-th; the page rewrites that to /l/<document>/<n>), the number of remote images left out, and whether the email sets its own
// colours. ImageAddresses is where the images load from, as the core listed them for the allowed page;
// the policy takes its sources from these and from nothing else. Trackers is the pixels the core
// removed. BlockLate is the strict reading: an image that starts after the page has loaded is refused.
sealed record MailContent(
    string Html,
    IReadOnlyList<MailLink> Links,
    int RemoteImages,
    bool OwnColours,
    IReadOnlyList<string>? ImageAddresses = null,
    int Trackers = 0,
    bool BlockLate = false);

static class MailPage
{
    const string LinkPrefix = "https://" + RequestPolicy.MailHost + "/l/";

    // An email that sets its own colours was written for a light page and stays on one. Its links
    // carry the number of the document they are shown in, so a click on a page that is being
    // replaced can never be read against the links of the email that replaces it.
    public static string Build(MailContent mail, bool dark, double zoom, int document)
    {
        var scheme = dark && !mail.OwnColours
            ? "html { color-scheme: dark; background: #1c1c1e; color: #e5e5e7; } a { color: #8ab4ff; }"
            : "html { color-scheme: light; background: #ffffff; color: #1c1c1e; }";
        var html = mail.Html.Replace(LinkPrefix, $"{LinkPrefix}{document}/", StringComparison.OrdinalIgnoreCase);
        var factor = zoom.ToString("0.##", CultureInfo.InvariantCulture);
        return $"<!doctype html><html><head><meta charset=\"utf-8\"><style>{scheme} body {{ margin: 0; padding: 8px; zoom: {factor}; }}</style></head><body>{html}</body></html>";
    }
}
