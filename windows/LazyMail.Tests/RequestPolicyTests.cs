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
    [InlineData("https://user:pw@a.com/")]
    [InlineData("https://user@a.com/")]
    [InlineData("https://a.com;x/")]
    [InlineData("https://a.com:0/x.png")]
    [InlineData("javascript:alert(1)")]
    [InlineData("http://127.0.0.1.example.com")]
    [InlineData("https://[fe80::1%25eth0]/a.png")]
    [InlineData("ftp://example.com/a.png")]
    [InlineData("")]
    [InlineData(null)]
    public void RefusesAnythingElse(string? url)
    {
        Assert.Null(ImageSource.From(url));
    }

    [Fact]
    public void RefusesAHostOverTheDnsLimit()
    {
        var label = new string('a', 63);
        var long254 = string.Join('.', label, label, label, label, "com");
        Assert.True(long254.Length > 253);
        Assert.Null(ImageSource.From($"https://{long254}/x.png"));
        Assert.NotNull(ImageSource.From($"https://{label}.com/x.png"));
    }

    [Fact]
    public void KeepsThePortOfAnIpv6Source()
    {
        Assert.Equal("https://[2001:db8::1]:9000", ImageSource.From("https://[2001:db8::1]:9000/p.gif")!.Value.ToString());
    }

    static RequestPolicy MailWith(params string[] images)
    {
        var policy = RequestPolicy.ForMail();
        policy.Open(1, images);
        return policy;
    }

    [Fact]
    public void AnImageSourceMatchesSchemeHostAndPortSeparately()
    {
        var policy = MailWith("https://img.example.com/a.png", "http://127.0.0.1:5000/x");
        Assert.True(policy.Permits(new Uri("https://img.example.com/other.png"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("https://img.example.com:8443/a.png"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("http://img.example.com/a.png"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("https://evil.example.com/a.png"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("https://example.com/a.png"), RequestContext.Image));
        Assert.True(policy.Permits(new Uri("http://127.0.0.1:5000/pixel"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("http://127.0.0.1:5001/pixel"), RequestContext.Image));
        Assert.False(policy.Permits(new Uri("http://localhost:5000/pixel"), RequestContext.Image));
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
    [InlineData(RequestContext.Ping, false)]
    [InlineData(RequestContext.Other, false)]
    public void LetsAnAllowedHostLoadImagesOnly(RequestContext context, bool permitted)
    {
        Assert.Equal(permitted, MailWith("https://img.example.com/a.png").Permits(new Uri("https://img.example.com/a.png"), context));
    }

    [Fact]
    public void AMailViewServesOnlyTheEmailItWasOpenedWith()
    {
        var policy = RequestPolicy.ForMail();
        var uri = policy.Open(7, []);
        Assert.Equal($"https://{RequestPolicy.MailHost}/m/7", uri.AbsoluteUri);
        Assert.True(policy.Permits(uri, RequestContext.Document));
        Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.MailHost}/m/8"), RequestContext.Document));
        Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.MailHost}/m/7/x"), RequestContext.Document));
        Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.MailHost}/l/0"), RequestContext.Document));
        Assert.False(policy.Permits(uri, RequestContext.Image));
        Assert.False(policy.Permits(uri, RequestContext.Stylesheet));
        Assert.False(policy.Permits(new Uri($"http://{RequestPolicy.MailHost}/m/7"), RequestContext.Document));
        Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.AppHost}/editor.html"), RequestContext.Document));
    }

    [Fact]
    public void TheSameSourceTwiceAppearsOnce()
    {
        var policy = MailWith("https://img.example.com/a.png", "https://IMG.example.com/b.png");
        Assert.Single(policy.Allowed);
        var header = policy.HeaderPolicy();
        Assert.Equal(header.IndexOf("https://img.example.com"), header.LastIndexOf("https://img.example.com"));
    }

    [Fact]
    public void OnlyTheValidSourcesOfAMixedListReachThePolicy()
    {
        var policy = MailWith("https:", "*", "'self'", "https://a.com/x", "https://ok.example");
        Assert.Contains("img-src cid: data: https://a.com https://ok.example;", policy.HeaderPolicy());
        Assert.Equal(2, policy.Allowed.Count);
    }

    [Fact]
    public void OpeningAnotherEmailReplacesTheSourcesAndThePage()
    {
        var policy = RequestPolicy.ForMail();
        var first = policy.Open(1, ["https://img.example.com/a.png"]);
        var second = policy.Open(2, []);
        Assert.False(policy.Permits(new Uri("https://img.example.com/a.png"), RequestContext.Image));
        Assert.False(policy.Permits(first, RequestContext.Document));
        Assert.True(policy.Permits(second, RequestContext.Document));
    }

    [Theory]
    [InlineData("https://mail.alazy.invalid/l/5/0", 0)]
    [InlineData("https://MAIL.alazy.invalid/l/5/12", 12)]
    [InlineData("https://mail.alazy.invalid/l/5/12?x=1", 12)]
    [InlineData("https://mail.alazy.invalid/l/5/", null)]
    [InlineData("https://mail.alazy.invalid/l/5/-1", null)]
    [InlineData("https://mail.alazy.invalid/l/5/1x", null)]
    [InlineData("https://mail.alazy.invalid/l/5/99999999999", null)]
    [InlineData("https://mail.alazy.invalid/l/5", null)]
    [InlineData("https://mail.alazy.invalid/l/0", null)]
    [InlineData("https://mail.alazy.invalid/l/4/0", null)]
    [InlineData("https://mail.alazy.invalid/l/55/0", null)]
    [InlineData("https://mail.alazy.invalid/l/5/1/2", null)]
    [InlineData("https://mail.alazy.invalid/m/5", null)]
    [InlineData("http://mail.alazy.invalid/l/5/0", null)]
    [InlineData("https://example.com/l/5/0", null)]
    [InlineData("https://mail.alazy.invalid.example.com/l/5/0", null)]
    [InlineData("https://app.alazy.invalid/l/5/0", null)]
    public void ReadsTheLinkNumberOfARewrittenLink(string url, int? index)
    {
        var policy = RequestPolicy.ForMail();
        policy.Open(5, []);
        Assert.Equal(index, policy.LinkIndex(new Uri(url)));
    }

    [Fact]
    public void ALinkOfAnEarlierEmailIsNothingOnceAnotherIsOpen()
    {
        var policy = RequestPolicy.ForMail();
        policy.Open(1, []);
        var old = new Uri($"https://{RequestPolicy.MailHost}/l/1/0");
        Assert.Equal(0, policy.LinkIndex(old));
        policy.Open(2, []);
        Assert.Null(policy.LinkIndex(old));
        Assert.Equal(0, policy.LinkIndex(new Uri($"https://{RequestPolicy.MailHost}/l/2/0")));
    }

    [Fact]
    public void NoLinkIsReadBeforeAnEmailIsOpen()
    {
        Assert.Null(RequestPolicy.ForMail().LinkIndex(new Uri($"https://{RequestPolicy.MailHost}/l//0")));
        Assert.Null(RequestPolicy.ForMail().LinkIndex(new Uri($"https://{RequestPolicy.MailHost}/l/0")));
    }

    [Fact]
    public void TheAppViewLoadsItsOwnFilesInAnyContextAndNothingElse()
    {
        var policy = RequestPolicy.ForApp();
        foreach (var context in Enum.GetValues<RequestContext>())
        {
            Assert.True(policy.Permits(new Uri($"https://{RequestPolicy.AppHost}/editor.js"), context));
            Assert.False(policy.Permits(new Uri("https://img.example.com/a.png"), context));
            Assert.False(policy.Permits(new Uri("http://127.0.0.1:5000/pixel"), context));
            Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.MailHost}/m/0"), context));
        }
        Assert.False(policy.Permits(new Uri($"http://{RequestPolicy.AppHost}/editor.js"), RequestContext.Script));
        Assert.False(policy.Permits(new Uri($"https://{RequestPolicy.AppHost}.example.com/editor.js"), RequestContext.Script));
        Assert.Null(policy.LinkIndex(new Uri($"https://{RequestPolicy.AppHost}/l/0/0")));
    }

    [Fact]
    public void ListsTheAllowedSourcesInTheMailPolicy()
    {
        var none = MailWith().HeaderPolicy();
        Assert.Contains("img-src cid: data:;", none);
        var policy = MailWith("https://img.example.com/a.png", "https://x'; script-src *", "http://127.0.0.1:5000/x").HeaderPolicy();
        Assert.Contains("img-src cid: data: https://img.example.com http://127.0.0.1:5000;", policy);
        foreach (var directive in new[] { "default-src 'none'", "style-src 'unsafe-inline'", "base-uri 'none'", "form-action 'none'", "frame-src 'none'" })
            Assert.Contains(directive, policy);
        Assert.DoesNotContain("script-src", policy);
    }

    [Fact]
    public void ServesAMailPageWithItsPolicyAndNoReferrer()
    {
        var policy = MailWith("https://img.example.com/a.png");
        var headers = policy.Headers("text/html; charset=utf-8");
        Assert.Contains($"Content-Security-Policy: {policy.HeaderPolicy()}\r\n", headers);
        Assert.Contains("Referrer-Policy: no-referrer\r\n", headers);
        Assert.Contains("X-DNS-Prefetch-Control: off\r\n", headers);
        Assert.Contains("X-Content-Type-Options: nosniff\r\n", headers);
        Assert.Contains("Cache-Control: no-store\r\n", headers);
        Assert.Contains("Content-Type: text/html; charset=utf-8\r\n", headers);
    }

    [Fact]
    public void TheCheckCanLeaveThePolicyHeaderOut()
    {
        var headers = MailWith().Headers("text/html; charset=utf-8", withPolicy: false);
        Assert.DoesNotContain("Content-Security-Policy", headers);
        Assert.Contains("Referrer-Policy: no-referrer", headers);
    }

    [Fact]
    public void TheEditorPageGetsScriptsFromItsOwnHostAndDataImagesOnly()
    {
        var policy = RequestPolicy.ForApp();
        var page = policy.Headers("text/html; charset=utf-8");
        Assert.Contains("script-src 'self'", page);
        Assert.Contains("img-src data:;", page);
        Assert.Contains("default-src 'none'", page);
        Assert.DoesNotContain("Referrer-Policy", page);
        Assert.DoesNotContain("Content-Security-Policy", policy.Headers("text/javascript; charset=utf-8"));
    }

    [Theory]
    [InlineData("https://app.alazy.invalid/editor.html", true)]
    [InlineData("https://APP.alazy.invalid/", true)]
    [InlineData("https://evil.example.com/editor.html", false)]
    [InlineData("https://mail.alazy.invalid/m/1", false)]
    [InlineData("http://app.alazy.invalid/editor.html", false)]
    [InlineData("about:srcdoc", false)]
    [InlineData("", false)]
    [InlineData(null, false)]
    public void AcceptsMessagesOnlyFromItsOwnPage(string? source, bool accepted)
    {
        Assert.Equal(accepted, RequestPolicy.ForApp().AcceptsMessage(source));
    }

    [Fact]
    public void TheSourcesComeFromTheCoresAddressesOnly()
    {
        var policy = MailWith("https://a.example.com/x.png", "https://c.example.com:8443/2.png", "https://[2001:db8::1]:9000/p.gif");
        Assert.Contains("img-src cid: data: https://a.example.com https://c.example.com:8443 https://[2001:db8::1]:9000;", policy.HeaderPolicy());
        Assert.False(policy.Permits(new Uri("https://b.example.com/1.png"), RequestContext.Image));
    }

    [Fact]
    public void AnAddressThatCannotBeASourceIsLeftOut()
    {
        var policy = MailWith("http://tracker.example.com/x.png", "data:image/png;base64,AAAA", "//cdn.example.com/x.png");
        Assert.Empty(policy.Allowed);
        Assert.Contains("img-src cid: data:;", policy.HeaderPolicy());
    }

    [Fact]
    public void AllowedImagesLoadAfterThePageLoadedWhenLateLoadsAreNotBlocked()
    {
        var policy = RequestPolicy.ForMail();
        policy.Open(1, ["https://img.example.com/a.png"]);
        policy.PageLoaded();
        Assert.True(policy.Permits(new Uri("https://img.example.com/hover.png"), RequestContext.Image));
    }

    [Fact]
    public void WithLateLoadsBlockedAnImageStartedAfterThePageLoadedIsRefused()
    {
        var policy = RequestPolicy.ForMail();
        var page = policy.Open(1, ["https://img.example.com/a.png"], blockLate: true);
        var image = new Uri("https://img.example.com/a.png");
        Assert.True(policy.Permits(image, RequestContext.Image));
        policy.PageLoaded();
        Assert.False(policy.Permits(image, RequestContext.Image));
        Assert.True(policy.Permits(page, RequestContext.Document));
    }

    [Fact]
    public void OpeningTheEmailAgainLetsItsImagesLoadAgain()
    {
        var policy = RequestPolicy.ForMail();
        policy.Open(1, ["https://img.example.com/a.png"], blockLate: true);
        policy.PageLoaded();
        policy.Open(2, ["https://img.example.com/a.png"], blockLate: true);
        Assert.True(policy.Permits(new Uri("https://img.example.com/a.png"), RequestContext.Image));
    }
}
