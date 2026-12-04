namespace LazyMail.Tests;

public class MailtoLinkTests
{
    [Fact]
    public void ReadsTheAddressAndTheHeaders()
    {
        var link = MailtoLink.Parse(new Uri("mailto:a@example.com?cc=c@example.com&bcc=d@example.com&subject=Hello%20there&body=Line%20one%0D%0ALine%20two"));
        Assert.Equal("a@example.com", link.To);
        Assert.Equal("c@example.com", link.Cc);
        Assert.Equal("d@example.com", link.Bcc);
        Assert.Equal("Hello there", link.Subject);
        Assert.Equal("Line one\r\nLine two", link.Body);
    }

    [Fact]
    public void AToHeaderAddsToTheAddress()
    {
        var link = MailtoLink.Parse(new Uri("mailto:a@example.com?to=b@example.com"));
        Assert.Equal("a@example.com, b@example.com", link.To);
    }

    [Fact]
    public void HeadersLoseLineBreaksAndOtherHeadersAreIgnored()
    {
        var link = MailtoLink.Parse(new Uri("mailto:a@example.com?subject=one%0D%0ABcc:%20x@example.com&attach=C:%5Csecret.txt&from=z@example.com"));
        Assert.Equal("one  Bcc: x@example.com", link.Subject);
        Assert.Equal("", link.Bcc);
    }

    [Fact]
    public void AnAddressAloneIsEnough()
    {
        var link = MailtoLink.Parse(new Uri("mailto:someone@example.com"));
        Assert.Equal("someone@example.com", link.To);
        Assert.Equal("", link.Subject);
    }
}
