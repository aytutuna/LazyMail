namespace LazyMail.Tests;

public class RequestPolicyTests
{
    [Theory]
    [InlineData("https://img.example.com/a.png", "https://img.example.com")]
    [InlineData("https://img.example.com:8443/a.png", "https://img.example.com:8443")]
    [InlineData("https://IMG.Example.com/a.png", "https://img.example.com")]
    [InlineData("https://203.0.113.9/a.png", "https://203.0.113.9")]
    [InlineData("https://[2001:db8::1]/a.png", "https://[2001:db8::1]")]
    [InlineData("http://127.0.0.1:5000/a.png", "http://127.0.0.1:5000")]
    [InlineData("http://localhost/a.png", "http://localhost")]
    [InlineData("http://[::1]:8080/a.png", "http://[::1]:8080")]
    public void BuildsASourceFromTheParsedUrl(string url, string source)
    {
        Assert.Equal(source, ImageSource.From(url)!.Value.ToString());
    }

    [Theory]
    [InlineData("http://example.com/a.png")]
    [InlineData("http://192.168.1.5/a.png")]
    [InlineData("https:")]
    [InlineData("http:")]
    [InlineData("data:image/png;base64,AAAA")]
    [InlineData("cid:image001")]
    [InlineData("'self'")]
    [InlineData("*")]
    [InlineData("https://*.example.com/a.png")]
    [InlineData("https://example.com; script-src *")]
    [InlineData("https://exa mple.com/a.png")]
    [InlineData("https://example.com'/a.png")]
    [InlineData("https://[fe80::1%25eth0]/a.png")]
    [InlineData("ftp://example.com/a.png")]
    [InlineData("")]
    [InlineData(null)]
    public void RefusesAnythingElse(string? url)
    {
        Assert.Null(ImageSource.From(url));
    }

    [Fact]
    public void MatchesSchemeHostAndPortSeparately()
    {
        var policy = new RequestPolicy();
        policy.Allow(["https://img.example.com/a.png", "http://127.0.0.1:5000/x"]);
        Assert.True(policy.Allows(new Uri("https://img.example.com/other.png")));
        Assert.False(policy.Allows(new Uri("https://img.example.com:8443/a.png")));
        Assert.False(policy.Allows(new Uri("http://img.example.com/a.png")));
        Assert.False(policy.Allows(new Uri("https://evil.example.com/a.png")));
        Assert.False(policy.Allows(new Uri("https://example.com/a.png")));
        Assert.True(policy.Allows(new Uri("http://127.0.0.1:5000/pixel")));
        Assert.False(policy.Allows(new Uri("http://127.0.0.1:5001/pixel")));
        Assert.False(policy.Allows(new Uri("http://localhost:5000/pixel")));
    }

    [Fact]
    public void AllowsOnlyItsOwnHostWithoutAList()
    {
        var policy = new RequestPolicy();
        Assert.True(policy.Allows(new Uri($"https://{RequestPolicy.VirtualHost}/viewer.js")));
        Assert.False(policy.Allows(new Uri($"http://{RequestPolicy.VirtualHost}/viewer.js")));
        Assert.False(policy.Allows(new Uri("https://app.alazy.invalid.example.com/viewer.js")));
        Assert.False(policy.Allows(new Uri("https://example.com/a.png")));
        Assert.False(policy.Allows(new Uri("http://127.0.0.1:5000/pixel")));
    }

    [Fact]
    public void ANewEmailReplacesTheList()
    {
        var policy = new RequestPolicy();
        policy.Allow(["https://img.example.com/a.png"]);
        policy.Allow([]);
        Assert.False(policy.Allows(new Uri("https://img.example.com/a.png")));
    }

    [Fact]
    public void ListsTheAllowedSourcesInTheHeaderPolicy()
    {
        var policy = new RequestPolicy();
        Assert.Contains("img-src cid: data:;", policy.HeaderPolicy());
        policy.Allow(["https://img.example.com/a.png", "https://x'; script-src *", "http://127.0.0.1:5000/x"]);
        var header = policy.HeaderPolicy();
        Assert.Contains("img-src cid: data: https://img.example.com http://127.0.0.1:5000;", header);
        Assert.Contains("default-src 'none'", header);
        Assert.Contains("frame-src about:", header);
        Assert.DoesNotContain("script-src *", header);
    }

    [Fact]
    public void ServesThePolicyHeaderOnlyWithTheViewerPage()
    {
        var policy = new RequestPolicy();
        Assert.True(policy.IsViewer(new Uri($"https://{RequestPolicy.VirtualHost}/viewer.html?x=1")));
        Assert.False(policy.IsViewer(new Uri($"https://{RequestPolicy.VirtualHost}/editor.html")));
    }

    [Theory]
    [InlineData("https://app.alazy.invalid/viewer.html", true)]
    [InlineData("https://APP.alazy.invalid/", true)]
    [InlineData("https://evil.example.com/viewer.html", false)]
    [InlineData("http://app.alazy.invalid/viewer.html", false)]
    [InlineData("about:srcdoc", false)]
    [InlineData("", false)]
    [InlineData(null, false)]
    public void AcceptsMessagesOnlyFromItsOwnPage(string? source, bool accepted)
    {
        Assert.Equal(accepted, new RequestPolicy().AcceptsMessage(source));
    }

    [Theory]
    [InlineData(RequestContext.Image, true)]
    [InlineData(RequestContext.Document, false)]
    [InlineData(RequestContext.Script, false)]
    [InlineData(RequestContext.Fetch, false)]
    [InlineData(RequestContext.XmlHttpRequest, false)]
    [InlineData(RequestContext.Stylesheet, false)]
    [InlineData(RequestContext.Media, false)]
    [InlineData(RequestContext.Font, false)]
    [InlineData(RequestContext.Websocket, false)]
    public void LetsAnAllowedHostLoadImagesOnly(RequestContext context, bool permitted)
    {
        var policy = new RequestPolicy();
        policy.Allow(["https://img.example.com/a.png"]);
        Assert.Equal(permitted, policy.Permits(new Uri("https://img.example.com/a.png"), context));
    }

    [Theory]
    [InlineData(RequestContext.Image)]
    [InlineData(RequestContext.Document)]
    [InlineData(RequestContext.Script)]
    [InlineData(RequestContext.Fetch)]
    [InlineData(RequestContext.XmlHttpRequest)]
    [InlineData(RequestContext.Stylesheet)]
    [InlineData(RequestContext.Media)]
    [InlineData(RequestContext.Font)]
    [InlineData(RequestContext.Websocket)]
    public void OwnHostPassesInEveryContextAndOthersDoNot(RequestContext context)
    {
        var policy = new RequestPolicy();
        Assert.True(policy.Permits(new Uri($"https://{RequestPolicy.VirtualHost}/viewer.js"), context));
        Assert.False(policy.Permits(new Uri("https://img.example.com/a.png"), context));
    }
}
