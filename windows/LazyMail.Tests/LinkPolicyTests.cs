namespace LazyMail.Tests;

public class LinkPolicyTests
{
    [Theory]
    [InlineData("https://example.com/a?b=1")]
    [InlineData("http://example.com")]
    [InlineData("HTTPS://EXAMPLE.COM")]
    [InlineData("https://user@example.com:8443/x")]
    public void WebAddressesAskFirst(string url)
    {
        var decision = LinkPolicy.Decide(url);
        Assert.Equal(LinkKind.Web, decision.Kind);
        Assert.NotNull(decision.Uri);
    }

    [Fact]
    public void MailtoOpensCompose()
    {
        var decision = LinkPolicy.Decide("mailto:someone@example.com?subject=Hi");
        Assert.Equal(LinkKind.Compose, decision.Kind);
        Assert.Equal("someone", decision.Uri!.UserInfo);
        Assert.Equal("example.com", decision.Uri.Host);
    }

    [Theory]
    [InlineData("file:///C:/Windows/System32/calc.exe")]
    [InlineData(@"\\server\share\file.exe")]
    [InlineData("//server/share")]
    [InlineData("ms-msdt:/id PCWDiagnostic")]
    [InlineData("search-ms:query=x&crumb=location:\\\\evil")]
    [InlineData("javascript:alert(1)")]
    [InlineData(" javascript:alert(1)")]
    [InlineData("data:text/html,<script>alert(1)</script>")]
    [InlineData("ms-settings:network")]
    [InlineData("vbscript:msgbox(1)")]
    [InlineData("ftp://example.com/x")]
    [InlineData("tel:+15555550100")]
    [InlineData("about:blank")]
    [InlineData("cid:image001")]
    [InlineData("/relative/path")]
    [InlineData("https://")]
    [InlineData("")]
    [InlineData(null)]
    public void EverythingElseIsRefused(string? url)
    {
        var decision = LinkPolicy.Decide(url);
        Assert.Equal(LinkKind.Refused, decision.Kind);
        Assert.Null(decision.Uri);
    }
}
