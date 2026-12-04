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
    Reply,
    ReplyAll,
    Forward,
    Compose,
}

// The Gmail-style single keys of the message list (g then t is Sent, as in Gmail; g then s is
// Starred there and stays free here). Search comes with its screen.
sealed class Shortcuts
{
    bool afterG;

    // The characters that are not a key of their own on every layout: # is Shift+3 on a US keyboard
    // and elsewhere something else, so it is matched by what the key typed.
    public MailCommand? Typed(char c)
    {
        if (c != '#') return null;
        afterG = false;
        return MailCommand.Delete;
    }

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
                VirtualKey.T => MailCommand.GoSent,
                VirtualKey.D => MailCommand.GoDrafts,
                VirtualKey.A => MailCommand.GoArchive,
                _ => null,
            };
        }
        if (shift)
        {
            return key switch
            {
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
            case VirtualKey.R: return MailCommand.Reply;
            case VirtualKey.A: return MailCommand.ReplyAll;
            case VirtualKey.F: return MailCommand.Forward;
            case VirtualKey.C: return MailCommand.Compose;
            default: return null;
        }
    }
}
