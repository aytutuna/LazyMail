using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class MailAddressesTests
{
    [Fact]
    public void ReadsNamedAndBareAddressesSeparatedByCommasOrSemicolons()
    {
        var parsed = MailAddresses.Parse("Ann Lee <ann@x.test>, bob@x.test; \"Cy\" <cy@x.test>");
        Assert.Empty(parsed.Invalid);
        Assert.Equal(["ann@x.test", "bob@x.test", "cy@x.test"], parsed.Addresses.Select(a => a.Email));
        Assert.Equal(["Ann Lee", null, "Cy"], parsed.Addresses.Select(a => a.Name));
    }

    [Fact]
    public void ACommaInsideAQuotedNameDoesNotSplitIt()
    {
        var parsed = MailAddresses.Parse("\"Lee, Ann\" <ann@x.test>, bob@x.test");
        Assert.Equal(2, parsed.Addresses.Count);
        Assert.Equal("Lee, Ann", parsed.Addresses[0].Name);
    }

    [Theory]
    [InlineData("ann")]
    [InlineData("ann@")]
    [InlineData("@x.test")]
    [InlineData("a b@x.test")]
    [InlineData("a@b@x.test")]
    [InlineData("Ann <ann@x.test> extra")]
    [InlineData("Ann <>")]
    public void CollectsWhatIsNotAnAddress(string text)
    {
        var parsed = MailAddresses.Parse(text);
        Assert.Empty(parsed.Addresses);
        Assert.Single(parsed.Invalid);
    }

    [Fact]
    public void KeepsTheGoodAddressesBesideTheBadOnes()
    {
        var parsed = MailAddresses.Parse("ann@x.test, nope, bob@x.test");
        Assert.Equal(2, parsed.Addresses.Count);
        Assert.Equal(["nope"], parsed.Invalid);
    }

    [Fact]
    public void AnEmptyBoxHoldsNothing()
    {
        var parsed = MailAddresses.Parse("  ,; ");
        Assert.Empty(parsed.Addresses);
        Assert.Empty(parsed.Invalid);
    }

    [Fact]
    public void FormatsWhatItParses()
    {
        var text = "\"Lee, Ann\" <ann@x.test>, bob@x.test";
        Assert.Equal(text, MailAddresses.Format(MailAddresses.Parse(text).Addresses));
        Assert.Equal("Ann <ann@x.test>", MailAddresses.Format(new MailAddress("Ann", "ann@x.test")));
    }

    [Fact]
    public void ComparesAddressesWithoutCase()
    {
        Assert.True(MailAddresses.Same("Me@X.test", " me@x.test"));
        Assert.Equal("x.test", MailAddresses.Domain("Me@X.test"));
    }
}
