using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail;

// What the person does to the mail the list shows. A conversation is acted on through its
// messages that are in the list's view: archiving one from the Inbox leaves the replies they sent.
// An action that moved some of a conversation's messages before it failed; Undo puts those back.
sealed class PartialActionException(int done, int total, Exception inner) : Exception(null, inner)
{
    public int Done { get; } = done;
    public int Total { get; } = total;
}

sealed record TrashFolder(string AccountId, string Address, long FolderId, string Name, uint Count);

// The addresses that could not be emptied, and the folders left alone because they held more than
// the person was told, with the count they hold now.
sealed record EmptyResult(List<string> Failed, List<TrashFolder> Grown);

sealed class MailActions(CoreHost host)
{
    // What the last action wrote to the core's Undo list, so Undo puts back all of it and only it.
    readonly UndoStack undo = new();
    readonly List<Task> pending = [];

    Task<List<MessageSummary>> InView(MailRow row, Place place) => RowMessages.In(host, row, place, everyCopy: true);

    public Task Archive(MailRow row, Place place) => Each(row, place, (c, id) => c.ArchiveMessage(row.AccountId, id), undoable: true);

    public Task Trash(MailRow row, Place place) => Each(row, place, (c, id) => c.TrashMessage(row.AccountId, id), undoable: true);

    public Task DeleteForever(MailRow row, Place place) => Each(row, place, (c, id) => c.DeleteForever(row.AccountId, id), undoable: false);

    public Task Move(MailRow row, Place place, long folderId) => Each(row, place, (c, id) => c.MoveMessage(row.AccountId, id, folderId), undoable: true);

    // A Gmail message has no folder to move to: the label goes on, and the place it was in goes off,
    // which for the Inbox is archiving. Only the archive can be undone.
    public Task MoveToLabel(MailRow row, Place place, string label) => Each(row, place, (c, id) =>
    {
        c.EditLabel(row.AccountId, id, label, true);
        if (place.Role == "inbox") c.ArchiveMessage(row.AccountId, id);
        else if (place.View is CoreView.Label { Name: { } from } && !from.StartsWith('\\')) c.EditLabel(row.AccountId, id, from, false);
    }, undoable: place.Role == "inbox");

    Task Each(MailRow row, Place place, Action<Core, long> act, bool undoable)
    {
        var task = Do(row, place, act, undoable);
        lock (pending) pending.Add(task);
        _ = task.ContinueWith(t =>
        {
            lock (pending) pending.Remove(t);
        }, TaskScheduler.Default);
        return task;
    }

    async Task Do(MailRow row, Place place, Action<Core, long> act, bool undoable)
    {
        var number = undo.Begin();
        var messages = await InView(row, place);
        var written = new List<long>();
        var acted = 0;
        // The writes of one account run one after another; the entries are the ones this call added.
        try
        {
            await host.Write(row.AccountId, core =>
            {
                HashSet<long> before = undoable ? Entries(core, row.AccountId) : [];
                try
                {
                    foreach (var m in messages)
                    {
                        act(core, m.Id);
                        acted++;
                    }
                }
                finally
                {
                    if (undoable) written.AddRange(Entries(core, row.AccountId).Except(before));
                }
                return 0;
            });
        }
        catch (Exception e) when (written.Count > 0 && written.Count < messages.Count)
        {
            throw new PartialActionException(written.Count, messages.Count, e);
        }
        finally
        {
            undo.Finish(number, row.AccountId, written, undoable, acted);
        }
    }

    static HashSet<long> Entries(Core core, string accountId) => core.ActionUndoRows(accountId).Select(r => r.EntryId).ToHashSet();

    public async Task MarkRead(MailRow row, Place place, bool read)
    {
        var messages = await InView(row, place);
        // Marking unread marks the newest message, which is the one the list shows as new, in each
        // place the view holds it.
        var targets = read ? messages : Newest(messages);
        await host.Write(row.AccountId, core =>
        {
            foreach (var m in targets)
            {
                var flags = core.Message(row.AccountId, m.Id).Summary.Flags;
                if (flags.Seen != read) core.SetFlags(row.AccountId, m.Id, flags with { Seen = read });
            }
            return 0;
        });
    }

    // Returns whether the conversation is flagged afterwards.
    public async Task<bool> Flag(MailRow row, Place place)
    {
        var newest = Newest(await InView(row, place));
        return await host.Write(row.AccountId, core =>
        {
            var current = newest.Select(m => (m.Id, core.Message(row.AccountId, m.Id).Summary.Flags)).ToList();
            if (current.Count == 0) return false;
            // The copies end up alike, each way the first one is not.
            var flagged = !current[0].Flags.Flagged;
            foreach (var (id, flags) in current)
                if (flags.Flagged != flagged) core.SetFlags(row.AccountId, id, flags with { Flagged = flagged });
            return flagged;
        });
    }

    // The copies of the newest message share its date.
    static List<MessageSummary> Newest(List<MessageSummary> messages)
    {
        if (messages.Count == 0) return [];
        var date = messages.Max(m => m.Date);
        return messages.Where(m => m.Date == date).ToList();
    }

    // The shown messages count as read, and so does every copy of them in the list's view, since
    // the list counts unread over the copies.
    public async Task SetSeen(MailRow row, Place place, IEnumerable<MessageSummary> shown)
    {
        var ids = shown.Select(m => m.Id).Concat((await InView(row, place)).Select(m => m.Id)).Distinct().ToList();
        await host.Write(row.AccountId, core =>
        {
            foreach (var id in ids)
            {
                // The flags may have changed since the message was listed; only Seen is this call's.
                var flags = core.Message(row.AccountId, id).Summary.Flags;
                if (!flags.Seen) core.SetFlags(row.AccountId, id, flags with { Seen = true });
            }
            return 0;
        });
    }

    // The Trash folder of each account that has one, with what it holds, for the person to read before emptying.
    // Opened from one account's own Trash it is that account's alone.
    public Task<List<TrashFolder>> TrashFolders(string? onlyAccount) => host.Read(c =>
    {
        var found = new List<TrashFolder>();
        foreach (var account in c.Accounts())
        {
            if (onlyAccount is not null && account.Id != onlyAccount) continue;
            if (c.RoleView(account.Id, "trash") is not CoreView.Folder trash) continue;
            if (c.Folders(account.Id).FirstOrDefault(f => f.Id == trash.Id) is { } folder)
                found.Add(new TrashFolder(account.Id, account.Address, folder.Id, folder.Name, folder.Total));
        }
        return found;
    });

    // Empties the folders the person was shown, each account on its own. A folder that holds
    // more than they were told is left alone and comes back in the result to be asked about again.
    public async Task<EmptyResult> EmptyTrash(IEnumerable<TrashFolder> folders)
    {
        var failed = new List<string>();
        var grown = new List<TrashFolder>();
        foreach (var trash in folders)
        {
            try
            {
                var (gone, now) = await host.Write(trash.AccountId, core =>
                {
                    var holds = core.Folders(trash.AccountId).FirstOrDefault(f => f.Id == trash.FolderId)?.Total ?? 0;
                    if (holds > trash.Count) return (new List<long>(), holds);
                    // The entries whose mail is in this Trash go with it; an earlier archive or move stays.
                    var inTrash = core.ActionUndoRowsInFolder(trash.AccountId, trash.FolderId).Select(r => r.EntryId).ToList();
                    core.EmptyFolder(trash.AccountId, trash.FolderId, true);
                    return (inTrash, 0u);
                });
                if (now > 0) grown.Add(trash with { Count = now });
                else undo.Forget(trash.AccountId, gone);
            }
            catch (Exception)
            {
                failed.Add(trash.Address);
            }
        }
        return new EmptyResult(failed, grown);
    }

    // Puts the last action back. The core answers Busy while a rules or Organize run holds the
    // account; a few short waits usually outlast it.
    public async Task<UndoOutcome> Undo()
    {
        // The action's writes finish before its entries are counted; its caller reports a failure.
        Task[] running;
        lock (pending) running = [.. pending];
        try
        {
            await Task.WhenAll(running);
        }
        catch (Exception)
        {
        }
        return await undo.Undo(Revert);
    }

    async Task<bool> Revert(string accountId, long entryId)
    {
        long? retry = null;
        for (var attempt = 0; ; attempt++)
        {
            try
            {
                var result = await host.Write(accountId, core =>
                {
                    var rows = core.ActionUndoRows(accountId);
                    var message = rows.FirstOrDefault(r => r.EntryId == entryId)?.MessageId;
                    var known = rows.Select(r => r.EntryId).ToHashSet();
                    try
                    {
                        return core.ActionUndo(accountId, entryId);
                    }
                    catch (Exception)
                    {
                        // A label that would not go back leaves the core a new entry for it.
                        if (message is { } id)
                            retry = core.ActionUndoRows(accountId).FirstOrDefault(r => r.MessageId == id && !known.Contains(r.EntryId))?.EntryId;
                        throw;
                    }
                });
                return result is UndoResult.Restored;
            }
            catch (CoreException.Busy) when (attempt < 4)
            {
                await Task.Delay(500);
            }
            catch (CoreException.NotFound)
            {
                // Put back already, purged with the Trash, or past its 30 days.
                return false;
            }
            catch (Exception) when (retry is { } next)
            {
                undo.Replace(accountId, entryId, next);
                throw;
            }
        }
    }
}
