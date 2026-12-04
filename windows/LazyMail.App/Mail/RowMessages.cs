using uniffi.lazymail_core;

namespace LazyMail;

static class RowMessages
{
    // The messages a list row stands for. What is shown is the whole conversation, the person's own
    // replies included, without its deleted mail; in the Trash and Junk it is that deleted mail
    // itself. An action takes every copy of a message the list's view holds.
    public static async Task<List<MessageSummary>> In(CoreHost host, MailRow row, Place place, bool everyCopy = false)
    {
        if (row.Single)
            return [await host.Read(c => c.Message(row.AccountId, row.MessageId).Summary)];
        return await host.Read(c =>
        {
            if (!everyCopy && !place.Bin)
                return c.ThreadMessages(row.AccountId, row.ThreadId).ToList();
            // A place the account has no view for holds none of its messages.
            var view = place.ViewIn(c, row.AccountId);
            if (view is null) return [];
            return (everyCopy ? c.ViewThreadCopies(row.AccountId, view, row.ThreadId) : c.ViewThreadMessages(row.AccountId, view, row.ThreadId)).ToList();
        });
    }
}
