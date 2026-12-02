using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail;

// Where the list gets its rows: the conversations of every account for a role (Inbox, Sent and
// so on), or their single messages merged by date.
sealed class InboxSource(CoreHost host)
{
    // How far each account has been read, for the single-message list.
    readonly Dictionary<string, int> position = [];

    public string Role { get; set; } = "inbox";

    public bool Single { get; set; }

    public async Task<IReadOnlyList<MailRow>> Fetch(int offset, int limit)
    {
        if (!Single)
        {
            var threads = await host.Read(c => c.AllThreads(Role, (uint)offset, (uint)limit));
            return threads.Select(t => MailRow.Of(t.AccountId, t.Thread)).ToList();
        }
        return await FetchMessages(offset, limit);
    }

    // The newest of what each account has next, `limit` of them; an account moves on only by what was taken from it.
    async Task<IReadOnlyList<MailRow>> FetchMessages(int offset, int limit)
    {
        if (offset == 0) position.Clear();
        var role = Role;
        var candidates = await host.Read(c =>
        {
            var found = new List<(string Account, MessageSummary Message)>();
            foreach (var account in c.Accounts())
            {
                var view = c.Views(account.Id).FirstOrDefault(v => v.Role == role);
                if (view is null) continue;
                position.TryGetValue(account.Id, out var from);
                foreach (var m in c.Messages(account.Id, view.View, (uint)from, (uint)limit))
                    found.Add((account.Id, m));
            }
            return found;
        });
        var taken = candidates.OrderByDescending(x => x.Message.Date).Take(limit).ToList();
        foreach (var (account, _) in taken) position[account] = position.GetValueOrDefault(account) + 1;
        return taken.Select(x => MailRow.Of(x.Account, x.Message)).ToList();
    }

    // The folders a message of this account can be moved to.
    public Task<FolderInfo[]> Folders(string accountId) => host.Read(c => c.Folders(accountId));
}
