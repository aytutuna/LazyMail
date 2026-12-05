using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class ReportMailTests
{
    static DiagnosticLine Line(long time, string kind, string text, string? account = null) => new(time, account, kind, text);

    [Fact]
    public void ListsTheAppAndTheLogOldestFirst()
    {
        var text = ReportMail.Text("0.4.2", [Line(1_700_000_000, "task_failed", "rules: timed out"), Line(1_700_000_060, "needs_sign_in", "password changed", "acct1")]);
        var lines = text.Split("\r\n");
        Assert.StartsWith("Alazy 0.4.2, Windows ", lines[0]);
        Assert.Equal("2023-11-14 22:13:20Z task_failed rules: timed out", lines[1]);
        Assert.Equal("2023-11-14 22:14:20Z needs_sign_in acct1 password changed", lines[2]);
    }

    [Fact]
    public void ReportsNothingElseAboutThePcThanTheSystemVersion()
    {
        var header = ReportMail.Header("1.0.0");
        Assert.DoesNotContain(Environment.MachineName, header, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain(Environment.UserName, header, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void TheAddressGoesToSupportWithTheWholeLogWhenItFits()
    {
        var log = new[] { Line(1_700_000_000, "task_failed", "rules: timed out") };
        var (address, included) = ReportMail.Mailto("0.4.2", "Alazy problem report", log);
        Assert.Equal(1, included);
        Assert.Equal("mailto", address.Scheme);
        Assert.StartsWith("mailto:support@alazy.app?subject=Alazy%20problem%20report&body=", address.OriginalString);
        Assert.Contains(Uri.EscapeDataString("task_failed rules: timed out"), address.OriginalString);
    }

    [Fact]
    public void ALongLogKeepsTheNewestLinesThatFit()
    {
        var log = Enumerable.Range(0, 200).Select(i => Line(1_700_000_000 + i, "task_failed", $"sync step {i} failed")).ToArray();
        var (address, included) = ReportMail.Mailto("0.4.2", "Alazy problem report", log);
        Assert.InRange(address.OriginalString.Length, 1, 1800);
        Assert.InRange(included, 1, 199);
        var body = Uri.UnescapeDataString(address.OriginalString[(address.OriginalString.IndexOf("body=") + 5)..]);
        Assert.Contains("sync step 199 failed", body);
        Assert.DoesNotContain("sync step 0 failed", body);
        Assert.True(body.IndexOf($"sync step {200 - included} failed") < body.IndexOf("sync step 199 failed"));
    }
}
