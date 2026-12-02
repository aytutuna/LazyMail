using Windows.System;

namespace LazyMail.Tests;

public class ShortcutTests
{
    [Theory]
    [InlineData(VirtualKey.J, MailCommand.NextRow)]
    [InlineData(VirtualKey.K, MailCommand.PreviousRow)]
    [InlineData(VirtualKey.O, MailCommand.Open)]
    [InlineData(VirtualKey.Enter, MailCommand.Open)]
    [InlineData(VirtualKey.U, MailCommand.Back)]
    [InlineData(VirtualKey.E, MailCommand.Archive)]
    [InlineData(VirtualKey.Delete, MailCommand.Delete)]
    [InlineData(VirtualKey.S, MailCommand.Flag)]
    [InlineData(VirtualKey.Z, MailCommand.Undo)]
    public void MapsTheSingleKeys(VirtualKey key, MailCommand expected) =>
        Assert.Equal(expected, new Shortcuts().Press(key, shift: false));

    [Theory]
    [InlineData(VirtualKey.Number3, MailCommand.Delete)]
    [InlineData(VirtualKey.I, MailCommand.MarkRead)]
    [InlineData(VirtualKey.U, MailCommand.MarkUnread)]
    public void MapsTheShiftedKeys(VirtualKey key, MailCommand expected) =>
        Assert.Equal(expected, new Shortcuts().Press(key, shift: true));

    [Theory]
    [InlineData(VirtualKey.I, MailCommand.GoInbox)]
    [InlineData(VirtualKey.S, MailCommand.GoSent)]
    [InlineData(VirtualKey.D, MailCommand.GoDrafts)]
    [InlineData(VirtualKey.A, MailCommand.GoArchive)]
    [InlineData(VirtualKey.T, MailCommand.GoTrash)]
    public void GThenALetterGoesToAMailbox(VirtualKey second, MailCommand expected)
    {
        var s = new Shortcuts();
        Assert.Null(s.Press(VirtualKey.G, shift: false));
        Assert.Equal(expected, s.Press(second, shift: false));
    }

    [Fact]
    public void TheKeyAfterGIsTakenOnlyOnce()
    {
        var s = new Shortcuts();
        s.Press(VirtualKey.G, shift: false);
        s.Press(VirtualKey.I, shift: false);
        // Without the G in front, S is the flag again.
        Assert.Equal(MailCommand.Flag, s.Press(VirtualKey.S, shift: false));
    }

    [Fact]
    public void AKeyThatMeansNothingAfterGCancelsIt()
    {
        var s = new Shortcuts();
        s.Press(VirtualKey.G, shift: false);
        Assert.Null(s.Press(VirtualKey.X, shift: false));
        Assert.Equal(MailCommand.Archive, s.Press(VirtualKey.E, shift: false));
    }

    [Fact]
    public void LeavesWindowsShortcutsAlone()
    {
        var s = new Shortcuts();
        Assert.Null(s.Press(VirtualKey.E, shift: false, ctrlOrAlt: true));
        Assert.Null(s.Press(VirtualKey.Z, shift: false, ctrlOrAlt: true));
    }

    [Fact]
    public void IgnoresKeysItDoesNotKnow()
    {
        var s = new Shortcuts();
        Assert.Null(s.Press(VirtualKey.Q, shift: false));
        Assert.Null(s.Press(VirtualKey.Number3, shift: false));
    }
}
