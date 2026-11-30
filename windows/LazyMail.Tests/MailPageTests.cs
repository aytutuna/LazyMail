using System.Globalization;

namespace LazyMail.Tests;

public class MailPageTests
{
    static MailContent Mail(bool ownColours = false) => new("<p>Hello</p>", [], 0, ownColours);

    [Fact]
    public void PutsTheEmailInTheBodyOfAPageOfItsOwn()
    {
        var page = MailPage.Build(Mail(), dark: false, zoom: 1, document: 1);
        Assert.StartsWith("<!doctype html>", page);
        Assert.Contains("<body><p>Hello</p></body>", page);
    }

    [Fact]
    public void FollowsTheThemeForAnEmailWithoutColoursOfItsOwn()
    {
        var dark = MailPage.Build(Mail(), dark: true, zoom: 1, document: 1);
        Assert.Contains("color-scheme: dark", dark);
        Assert.Contains("background: #1c1c1e", dark);
        var light = MailPage.Build(Mail(), dark: false, zoom: 1, document: 1);
        Assert.Contains("color-scheme: light", light);
        Assert.DoesNotContain("color-scheme: dark", light);
    }

    [Fact]
    public void KeepsAnEmailWithColoursOfItsOwnOnALightPage()
    {
        var page = MailPage.Build(Mail(ownColours: true), dark: true, zoom: 1, document: 1);
        Assert.Contains("color-scheme: light", page);
        Assert.DoesNotContain("color-scheme: dark", page);
    }

    [Fact]
    public void NumbersTheLinksWithTheDocumentTheyAreShownIn()
    {
        var mail = new MailContent("<a href=\"https://mail.alazy.invalid/l/0\">a</a><a href=\"https://MAIL.alazy.invalid/l/3\">b</a>", [], 0, false);
        var page = MailPage.Build(mail, dark: false, zoom: 1, document: 7);
        Assert.Contains("href=\"https://mail.alazy.invalid/l/7/0\"", page);
        Assert.Contains("https://mail.alazy.invalid/l/7/3", page);
        Assert.DoesNotContain("/l/0\"", page);
    }

    [Theory]
    [InlineData(1.0, "zoom: 1;")]
    [InlineData(1.25, "zoom: 1.25;")]
    [InlineData(2.0, "zoom: 2;")]
    public void ZoomsTheBody(double zoom, string rule)
    {
        Assert.Contains(rule, MailPage.Build(Mail(), dark: false, zoom: zoom, document: 1));
    }

    [Fact]
    public void WritesZoomWithADotWhateverTheCulture()
    {
        var before = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = new CultureInfo("tr-TR");
        try
        {
            Assert.Contains("zoom: 1.5;", MailPage.Build(Mail(), dark: false, zoom: 1.5, document: 1));
        }
        finally
        {
            CultureInfo.CurrentCulture = before;
        }
    }
}
