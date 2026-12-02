using uniffi.lazymail_core;

namespace LazyMail;

// Where the list gets its rows: the conversations of every account for a role (Inbox, Sent and
// so on), or their single messages merged by date.
sealed class InboxSource(CoreHost host)
{
    // The rows the list holds now. An account is read on from the rows of it that are in the list,
    // so rows taken out by archiving or deleting are not skipped over.
    public Func<IEnumerable<MailRow>> Loaded { get; set; } = () => [];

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

    // The newest of what each account has next, `limit` of them.
    async Task<IReadOnlyList<MailRow>> FetchMessages(int offset, int limit)
    {
        var position = offset == 0 ? new Dictionary<string, int>() : Loaded().GroupBy(r => r.AccountId).ToDictionary(g => g.Key, g => g.Count());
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
        return candidates.OrderByDescending(x => x.Message.Date).Take(limit).Select(x => MailRow.Of(x.Account, x.Message)).ToList();
    }

    // The folders a message of this account can be moved to.
    public Task<FolderInfo[]> Folders(string accountId) => host.Read(c => c.Folders(accountId));
}
