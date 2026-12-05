using System.Text;
using uniffi.lazymail_core;

namespace LazyMail;

// The email a person can send with "Report a problem": a few facts about the app and the core's log,
// which holds no addresses, subjects or mail text.
static class ReportMail
{
    public const string To = "support@alazy.app";

    // Mail programs refuse mailto addresses much longer than this.
    const int MaxMailto = 1800;

    public static string Header(string version) =>
        $"Alazy {version}, Windows {Environment.OSVersion.Version}, {System.Runtime.InteropServices.RuntimeInformation.OSArchitecture}";

    public static string Line(DiagnosticLine line)
    {
        var time = DateTimeOffset.FromUnixTimeSeconds(line.Time).ToString("yyyy-MM-dd HH:mm:ss'Z'");
        return $"{time} {line.Kind}{(line.AccountId is null ? "" : " " + line.AccountId)} {line.Text}";
    }

    public static string Text(string version, IReadOnlyList<DiagnosticLine> log) =>
        string.Join("\r\n", log.Select(Line).Prepend(Header(version)));

    // The newest lines that fit in an address, oldest first. `Included` is how many made it.
    public static (Uri Address, int Included) Mailto(string version, string subject, IReadOnlyList<DiagnosticLine> log)
    {
        var start = $"mailto:{To}?subject={Uri.EscapeDataString(subject)}&body=";
        var body = new StringBuilder(Uri.EscapeDataString(Header(version)));
        var room = MaxMailto - start.Length - body.Length;
        var lines = new List<string>();
        for (var i = log.Count - 1; i >= 0; i--)
        {
            var escaped = Uri.EscapeDataString("\r\n" + Line(log[i]));
            if (escaped.Length > room) break;
            room -= escaped.Length;
            lines.Insert(0, escaped);
        }
        foreach (var line in lines) body.Append(line);
        return (new Uri(start + body), lines.Count);
    }
}
