using uniffi.lazymail_core;

namespace LazyMail;

// What the person does to the mail the list shows. A conversation is acted on through its
// messages that are in the list's view: archiving one from the Inbox leaves the replies they sent.
sealed class MailActions(CoreHost host)
{
    // The last thing done, so Undo can put back all of it and not only its newest message.
    record Batch(string AccountId, int Count);

    Batch? last;

    public bool CanUndo => last is not null;

    // The messages of the row that the list's view holds.
    public async Task<List<MessageSummary>> InView(MailRow row, string role)
    {
        if (row.Single)
            return [await host.Read(c => c.Message(row.AccountId, row.MessageId).Summary)];
        return await host.Read(c =>
        {
            var all = c.ThreadMessages(row.AccountId, row.ThreadId);
            var gmail = c.Accounts().FirstOrDefault(a => a.Id == row.AccountId)?.Provider == ProviderKind.Gmail;
            if (gmail && role == "inbox")
                return all.Where(m => c.Message(row.AccountId, m.Id).Labels.Contains(@"\Inbox")).ToList();
            var folder = c.Folders(row.AccountId).FirstOrDefault(f => f.Role == role);
            return folder is null ? all.ToList() : all.Where(m => m.FolderId == folder.Id).ToList();
        });
    }

    public Task Archive(MailRow row, string role) => Each(row, role, (c, id) => c.ArchiveMessage(row.AccountId, id), undoable: true);

    public Task Trash(MailRow row, string role) => Each(row, role, (c, id) => c.TrashMessage(row.AccountId, id), undoable: true);

    public Task DeleteForever(MailRow row, string role) => Each(row, role, (c, id) => c.DeleteForever(row.AccountId, id), undoable: false);

    public Task Move(MailRow row, string role, long folderId) => Each(row, role, (c, id) => c.MoveMessage(row.AccountId, id, folderId), undoable: true);

    async Task Each(MailRow row, string role, Action<Core, long> act, bool undoable)
    {
        var messages = await InView(row, role);
        // The writes of one account run one after another; the batch is the account's own.
        await host.Write(row.AccountId, core =>
        {
            foreach (var m in messages) act(core, m.Id);
            return 0;
        });
        last = undoable && messages.Count > 0 ? new Batch(row.AccountId, messages.Count) : null;
    }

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

    public Task SetSeen(string accountId, MessageSummary message) =>
        host.Write(accountId, core =>
        {
            core.SetFlags(accountId, message.Id, message.Flags with { Seen = true });
            return 0;
        });

    // Empties the Trash of every account after the person has confirmed.
    public async Task EmptyTrash()
    {
        foreach (var account in await host.Read(c => c.Accounts()))
            await host.Write(account.Id, core =>
            {
                if (core.Folders(account.Id).FirstOrDefault(f => f.Role == "trash") is { } trash)
                    core.EmptyFolder(account.Id, trash.Id, true);
                return 0;
            });
    }

    // The core answers Busy while a rules or Organize run holds the account; a few short waits
    // usually outlast it.
    public async Task<bool> Undo()
    {
        if (last is not { } batch) return false;
        for (var done = 0; done < batch.Count; done++)
        {
            for (var attempt = 0; ; attempt++)
            {
                try
                {
                    var result = await host.Write(batch.AccountId, core => core.UndoLast(batch.AccountId));
                    if (result is null) done = batch.Count;
                    break;
                }
                catch (CoreException.Busy) when (attempt < 4)
                {
                    await Task.Delay(500);
                }
            }
        }
        last = null;
        return true;
    }
}
