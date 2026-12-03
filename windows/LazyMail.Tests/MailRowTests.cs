using System.Globalization;

namespace LazyMail.Tests;

public class MailRowTests
{
    static readonly CultureInfo En = CultureInfo.GetCultureInfo("en-US");

    [Theory]
    [InlineData("Priya Natarajan", "PN")]
    [InlineData("priya", "P")]
    [InlineData("Mary Jane Watson", "MW")]
    [InlineData("jean-luc picard", "JP")]
    [InlineData("", "")]
    [InlineData("\u00C9lodie Dupont", "\u00C9D")]
    public void TakesTheInitialsOfTheFirstAndLastWord(string name, string expected) =>
        Assert.Equal(expected, MailRow.InitialsOf(name));

    [Fact]
    public void DoesNotCutALetterWithMarksInHalf()
    {
        // e followed by a combining acute is one letter.
        Assert.Equal("E\u0301", MailRow.InitialsOf("e\u0301lodie"));
    }

    [Theory]
    [InlineData("Priya", "p@x.example", "Priya")]
    [InlineData("  ", "pat@elsewhere.example", "pat")]
    [InlineData("", "no-at-sign", "no-at-sign")]
    public void NamesASender(string name, string address, string expected) =>
        Assert.Equal(expected, MailRow.Name(name, address));

    [Fact]
    public void ShowsTheTimeForToday()
    {
        var now = new DateTimeOffset(2026, 12, 2, 15, 0, 0, TimeSpan.Zero).ToLocalTime();
        var date = now.AddHours(-2);
        Assert.Equal(date.ToString("t", En), MailRow.TimeText(date, now, "Yesterday", En));
    }

    [Fact]
    public void SaysYesterdayDayNamesAndDates()
    {
        var now = new DateTimeOffset(2026, 12, 9, 12, 0, 0, TimeSpan.Zero).ToLocalTime();
        Assert.Equal("Yesterday", MailRow.TimeText(now.AddDays(-1), now, "Yesterday", En));
        Assert.Equal(now.AddDays(-3).ToString("ddd", En), MailRow.TimeText(now.AddDays(-3), now, "Yesterday", En));
        Assert.Equal(now.AddDays(-30).ToString("m", En), MailRow.TimeText(now.AddDays(-30), now, "Yesterday", En));
        Assert.Equal(now.AddYears(-1).ToString("d", En), MailRow.TimeText(now.AddYears(-1), now, "Yesterday", En));
    }

    [Fact]
    public void ReadsAsUnreadWithItsCountForAScreenReader()
    {
        var row = new MailRow("a", 1, 1, false, "Priya", "P", "Plans", "see you", DateTimeOffset.UnixEpoch, 3, 2, false, false);
        Assert.Equal("Unread, Priya (3), Plans, see you", row.ToString());
        Assert.Equal("Priya, Plans, see you", (row with { Count = 1, Unread = 0 }).ToString());
        Assert.Equal("Priya, Plans, see you, Flagged", (row with { Count = 1, Unread = 0, Flagged = true }).ToString());
    }
}
