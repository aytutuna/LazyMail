using uniffi.lazymail_core;

namespace LazyMail;

static class RowMessages
{
    // The messages a list row stands for in the mailbox it is listed in. In the Trash that is the
    // deleted messages of a conversation, not the ones it has elsewhere. An action takes every
    // copy of a message the view holds; what is shown lists one.
    public static async Task<List<MessageSummary>> In(CoreHost host, MailRow row, string role, bool everyCopy = false)
    {
        if (row.Single)
            return [await host.Read(c => c.Message(row.AccountId, row.MessageId).Summary)];
        return await host.Read(c =>
        {
            // A role the account has no view for holds none of its messages.
            var view = c.Views(row.AccountId).FirstOrDefault(v => v.Role == role)?.View;
            if (view is null) return [];
            return (everyCopy ? c.ViewThreadCopies(row.AccountId, view, row.ThreadId) : c.ViewThreadMessages(row.AccountId, view, row.ThreadId)).ToList();
        });
    }
}
