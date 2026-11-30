using System.Globalization;

namespace LazyMail.Tests;

public class MailPageTests
{
    static MailContent Mail(bool ownColours = false) => new("<p>Hello</p>", [], 0, ownColours);

    [Fact]
    public void PutsTheEmailInTheBodyOfAPageOfItsOwn()
    {
        var page = MailPage.Build(Mail(), dark: false, zoom: 1);
        Assert.StartsWith("<!doctype html>", page);
        Assert.Contains("<body><p>Hello</p></body>", page);
    }

    [Fact]
    public void FollowsTheThemeForAnEmailWithoutColoursOfItsOwn()
    {
        var dark = MailPage.Build(Mail(), dark: true, zoom: 1);
        Assert.Contains("color-scheme: dark", dark);
        Assert.Contains("background: #1c1c1e", dark);
        var light = MailPage.Build(Mail(), dark: false, zoom: 1);
        Assert.Contains("color-scheme: light", light);
        Assert.DoesNotContain("color-scheme: dark", light);
    }

    [Fact]
    public void KeepsAnEmailWithColoursOfItsOwnOnALightPage()
    {
        var page = MailPage.Build(Mail(ownColours: true), dark: true, zoom: 1);
        Assert.Contains("color-scheme: light", page);
        Assert.DoesNotContain("color-scheme: dark", page);
    }

    [Theory]
    [InlineData(1.0, "zoom: 1;")]
    [InlineData(1.25, "zoom: 1.25;")]
    [InlineData(2.0, "zoom: 2;")]
    public void ZoomsTheBody(double zoom, string rule)
    {
        Assert.Contains(rule, MailPage.Build(Mail(), dark: false, zoom: zoom));
    }

    [Fact]
    public void WritesZoomWithADotWhateverTheCulture()
    {
        var before = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = new CultureInfo("tr-TR");
        try
        {
            Assert.Contains("zoom: 1.5;", MailPage.Build(Mail(), dark: false, zoom: 1.5));
        }
        finally
        {
            CultureInfo.CurrentCulture = before;
        }
    }
}
