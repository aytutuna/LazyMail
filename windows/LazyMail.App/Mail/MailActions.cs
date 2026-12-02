using uniffi.lazymail_core;

namespace LazyMail;

// What the person does to the mail the list shows. A conversation is acted on through its
// messages that are in the list's view: archiving one from the Inbox leaves the replies they sent.
sealed class MailActions(CoreHost host)
{
    // What the last action wrote to the core's Undo list, so Undo puts back all of it and only it.
    readonly UndoStack undo = new();
    Task pending = Task.CompletedTask;

    Task<List<MessageSummary>> InView(MailRow row, string role) => RowMessages.In(host, row, role, everyCopy: true);

    public Task Archive(MailRow row, string role) => Each(row, role, (c, id) => c.ArchiveMessage(row.AccountId, id), undoable: true);

    public Task Trash(MailRow row, string role) => Each(row, role, (c, id) => c.TrashMessage(row.AccountId, id), undoable: true);

    public Task DeleteForever(MailRow row, string role) => Each(row, role, (c, id) => c.DeleteForever(row.AccountId, id), undoable: false);

    public Task Move(MailRow row, string role, long folderId) => Each(row, role, (c, id) => c.MoveMessage(row.AccountId, id, folderId), undoable: true);

    Task Each(MailRow row, string role, Action<Core, long> act, bool undoable) => pending = Do(row, role, act, undoable);

    async Task Do(MailRow row, string role, Action<Core, long> act, bool undoable)
    {
        var messages = await InView(row, role);
        var written = new List<long>();
        var ran = false;
        // The writes of one account run one after another; the entries are the ones this call added.
        try
        {
            await host.Write(row.AccountId, core =>
            {
                ran = true;
                HashSet<long> before = undoable ? Entries(core, row.AccountId) : [];
                try
                {
                    foreach (var m in messages) act(core, m.Id);
                }
                finally
                {
                    if (undoable) written.AddRange(Entries(core, row.AccountId).Except(before));
                }
                return 0;
            });
        }
        finally
        {
            // A write that never started leaves the earlier action's Undo as it was.
            if (ran) undo.Record(row.AccountId, written);
        }
    }

    static HashSet<long> Entries(Core core, string accountId) => core.ActionUndoRows(accountId).Select(r => r.EntryId).ToHashSet();

    public async Task MarkRead(MailRow row, string role, bool read)
    {
        var messages = await InView(row, role);
        // Marking unread marks the newest message, which is the one the list shows as new.
        var targets = read ? messages.Where(m => !m.Flags.Seen) : messages.TakeLast(1).Where(m => m.Flags.Seen);
        await host.Write(row.AccountId, core =>
        {
            foreach (var m in targets) core.SetFlags(row.AccountId, m.Id, m.Flags with { Seen = read });
            return 0;
        });
    }

    public async Task Flag(MailRow row, string role)
    {
        var newest = (await InView(row, role)).TakeLast(1).ToList();
        await host.Write(row.AccountId, core =>
        {
            foreach (var m in newest) core.SetFlags(row.AccountId, m.Id, m.Flags with { Flagged = !m.Flags.Flagged });
            return 0;
        });
    }

    public Task SetSeen(string accountId, IEnumerable<MessageSummary> messages) =>
        host.Write(accountId, core =>
        {
            foreach (var message in messages)
            {
                // The flags may have changed since the message was listed; only Seen is this call's.
                var flags = core.Message(accountId, message.Id).Summary.Flags;
                if (!flags.Seen) core.SetFlags(accountId, message.Id, flags with { Seen = true });
            }
            return 0;
        });

    // Empties the Trash of every account after the person has confirmed, each account on its own,
    // and returns the addresses of the accounts that could not be emptied.
    public async Task<List<string>> EmptyTrash()
    {
        var failed = new List<string>();
        foreach (var account in await host.Read(c => c.Accounts()))
        {
            try
            {
                await host.Write(account.Id, core =>
                {
                    // The folder the Trash list shows, which Views picks by name without regard to case.
                    if (core.Views(account.Id).FirstOrDefault(v => v.Role == "trash")?.View is uniffi.lazymail_core.MailView.Folder trash)
                        core.EmptyFolder(account.Id, trash.Id, true);
                    return 0;
                });
            }
            catch (Exception)
            {
                failed.Add(account.Address);
            }
        }
        return failed;
    }

    // Puts the last action back. The core answers Busy while a rules or Organize run holds the
    // account; a few short waits usually outlast it.
    public async Task<UndoOutcome> Undo()
    {
        // The action's writes finish before its entries are counted; its caller reports a failure.
        try
        {
            await pending;
        }
        catch (Exception)
        {
        }
        return await undo.Undo(Revert);
    }

    async Task Revert(string accountId, long entryId)
    {
        for (var attempt = 0; ; attempt++)
        {
            try
            {
                await host.Write(accountId, core => core.ActionUndo(accountId, entryId));
                return;
            }
            catch (CoreException.Busy) when (attempt < 4)
            {
                await Task.Delay(500);
            }
            catch (CoreException.NotFound)
            {
                // Put back already, or past its 30 days.
                return;
            }
        }
    }
}
