using Windows.System;

namespace LazyMail;

public enum MailCommand
{
    NextRow,
    PreviousRow,
    Open,
    Back,
    Archive,
    Delete,
    Flag,
    MarkRead,
    MarkUnread,
    Undo,
    GoInbox,
    GoSent,
    GoDrafts,
    GoArchive,
    GoTrash,
}

// The Gmail-style single keys of the message list. Reply, compose and search keys come with the
// screens they open.
sealed class Shortcuts
{
    bool afterG;

    public MailCommand? Press(VirtualKey key, bool shift, bool ctrlOrAlt = false)
    {
        var wasG = afterG;
        afterG = false;
        if (ctrlOrAlt) return null;
        if (wasG && !shift)
        {
            return key switch
            {
                VirtualKey.I => MailCommand.GoInbox,
                VirtualKey.S => MailCommand.GoSent,
                VirtualKey.D => MailCommand.GoDrafts,
                VirtualKey.A => MailCommand.GoArchive,
                VirtualKey.T => MailCommand.GoTrash,
                _ => null,
            };
        }
        if (shift)
        {
            return key switch
            {
                VirtualKey.Number3 => MailCommand.Delete,
                VirtualKey.I => MailCommand.MarkRead,
                VirtualKey.U => MailCommand.MarkUnread,
                _ => null,
            };
        }
        switch (key)
        {
            case VirtualKey.G:
                afterG = true;
                return null;
            case VirtualKey.J: return MailCommand.NextRow;
            case VirtualKey.K: return MailCommand.PreviousRow;
            case VirtualKey.O:
            case VirtualKey.Enter: return MailCommand.Open;
            case VirtualKey.U: return MailCommand.Back;
            case VirtualKey.E: return MailCommand.Archive;
            case VirtualKey.Delete: return MailCommand.Delete;
            case VirtualKey.S: return MailCommand.Flag;
            case VirtualKey.Z: return MailCommand.Undo;
            default: return null;
        }
    }
}
