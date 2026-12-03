using uniffi.lazymail_core;

namespace LazyMail;

// Where the list gets its rows: the conversations of every account for a role (Inbox, Sent and
// so on), or their single messages merged by date.
sealed class InboxSource(CoreHost host)
{
    // The rows the list holds now. An account is read on from the rows of it that are in the list,
    // so rows taken out by archiving or deleting are not skipped over.
    public Func<IEnumerable<MailRow>> Loaded { get; set; } = () => [];

    const string SettingsFolder = "Alazy";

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
                var view = c.RoleView(account.Id, role);
                if (view is null) continue;
                position.TryGetValue(account.Id, out var from);
                foreach (var m in c.Messages(account.Id, view, (uint)from, (uint)limit))
                    found.Add((account.Id, m));
            }
            return found;
        });
        return candidates.OrderByDescending(x => x.Message.Date).Take(limit).Select(x => MailRow.Of(x.Account, x.Message)).ToList();
    }

    // Where a message of this account can be moved from the view with this role: the other
    // folders the person sees, leaving out Alazy's settings folder and Gmail's All Mail.
    public Task<List<(string Name, long FolderId)>> MoveTargets(string accountId, string from) => host.Read(c =>
    {
        var folders = c.Folders(accountId);
        var targets = new List<(string, long)>();
        foreach (var v in c.Views(accountId))
        {
            if (v.Role == from || v.Role == "all" || string.Equals(v.Name, SettingsFolder, StringComparison.OrdinalIgnoreCase)) continue;
            // TODO(4b): moving to a Gmail label comes with the label slice.
            long? id = v.View switch
            {
                uniffi.lazymail_core.MailView.Inbox => folders.FirstOrDefault(f => f.Role == "inbox")?.Id,
                uniffi.lazymail_core.MailView.Folder f => f.Id,
                _ => null,
            };
            if (id is { } folder) targets.Add((v.Name, folder));
        }
        return targets;
    });
}
