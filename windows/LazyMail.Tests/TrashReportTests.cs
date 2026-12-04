namespace LazyMail.Tests;

public class TrashReportTests
{
    [Fact]
    public void SaysTheTrashWasEmptiedWhenNothingWentWrong()
    {
        Assert.Equal(Strings.Get("StatusTrashEmptied"), TrashReport.Status([], []));
    }

    [Fact]
    public void NamesAFailedAccountWhenAnotherFolderIsLeftAlone()
    {
        var text = TrashReport.Status(["b@example.com"], ["a@example.com"]);
        Assert.Contains("b@example.com", text);
        Assert.Contains("a@example.com", text);
    }

    [Fact]
    public void NamesOnlyTheFailedAccountsWhenNothingGrew()
    {
        var text = TrashReport.Status([], ["a@example.com"]);
        Assert.Contains("a@example.com", text);
        Assert.DoesNotContain("left alone", text);
    }
}
