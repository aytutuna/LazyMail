using uniffi.lazymail_core;

namespace LazyMail;

static class RowMessages
{
    // The messages a list row stands for in the mailbox it is listed in. In the Trash that is the
    // deleted messages of a conversation, not the ones it has elsewhere.
    public static async Task<List<MessageSummary>> In(CoreHost host, MailRow row, string role)
    {
        if (row.Single)
            return [await host.Read(c => c.Message(row.AccountId, row.MessageId).Summary)];
        return await host.Read(c =>
        {
            // A role the account has no view for holds none of its messages.
            var view = c.Views(row.AccountId).FirstOrDefault(v => v.Role == role)?.View;
            return view is null ? [] : c.ViewThreadMessages(row.AccountId, view, row.ThreadId).ToList();
        });
    }
}
