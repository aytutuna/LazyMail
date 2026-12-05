using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail;

// A folder or label the Move menu offers: a folder by its id, or on Gmail a label by its name.
sealed record MoveTarget(string Name, long FolderId, string? Label = null);

// Where the list gets its rows: the conversations of every account for a role (Inbox, Sent and
// so on) or of one account's folder or label, or their single messages merged by date, or the
// messages a search found.
sealed class InboxSource(CoreHost host)
{
    // The rows the list holds now. An account is read on from the rows of it that are in the list,
    // so rows taken out by archiving or deleting are not skipped over.
    public Func<IEnumerable<MailRow>> Loaded { get; set; } = () => [];

    const string SettingsFolder = "Alazy";

    public Place Place { get; set; } = Place.OfRole("inbox");

    public bool Single { get; set; }

    public async Task<IReadOnlyList<MailRow>> Fetch(int offset, int limit)
    {
        var place = Place;
        if (place.IsSearch) return await FetchMessages(offset, limit);
        if (place.View is not null)
        {
            var account = place.AccountId!;
            if (Single) return (await host.Read(c => c.Messages(account, place.View, (uint)offset, (uint)limit))).Select(m => MailRow.Of(account, m)).ToList();
            return (await host.Read(c => c.Threads(account, place.View, (uint)offset, (uint)limit))).Select(t => MailRow.Of(account, t)).ToList();
        }
        if (!Single)
        {
            var threads = await host.Read(c => c.AllThreads(place.Role, (uint)offset, (uint)limit));
            return threads.Select(t => MailRow.Of(t.AccountId, t.Thread)).ToList();
        }
        return await FetchMessages(offset, limit);
    }

    // The newest of what each account has next, `limit` of them. A search reads every account the
    // same way, as its own messages.
    async Task<IReadOnlyList<MailRow>> FetchMessages(int offset, int limit)
    {
        var position = offset == 0 ? new Dictionary<string, int>() : Loaded().GroupBy(r => r.AccountId).ToDictionary(g => g.Key, g => g.Count());
        var place = Place;
        var candidates = await host.Read(c =>
        {
            var found = new List<(string Account, MessageSummary Message)>();
            foreach (var account in c.Accounts())
            {
                position.TryGetValue(account.Id, out var from);
                if (place.IsSearch)
                {
                    var request = new SearchRequest(Text: place.Search!, From: null, To: null, Subject: null, FolderId: null, Label: null, After: null, Before: null, HasAttachment: false, Unread: false, Flagged: false, Limit: (uint)limit, Offset: (uint)from);
                    foreach (var m in c.Search(account.Id, request)) found.Add((account.Id, m));
                    continue;
                }
                var view = place.ViewIn(c, account.Id);
                if (view is null) continue;
                foreach (var m in c.Messages(account.Id, view, (uint)from, (uint)limit))
                    found.Add((account.Id, m));
            }
            return found;
        });
        return candidates.OrderByDescending(x => x.Message.Date).Take(limit).Select(x => MailRow.Of(x.Account, x.Message)).ToList();
    }

    // Where a message of this account can be moved from the view with this role: the other
    // folders the person sees, leaving out Alazy's settings folder and Gmail's All Mail, which is the
    // way back out of Gmail's Trash and Spam and so stays in the list there.
    public Task<List<MoveTarget>> MoveTargets(string accountId, Place from) => host.Read(c =>
    {
        var targets = new List<MoveTarget>();
        var gmail = c.Accounts().Any(a => a.Id == accountId && a.Provider == ProviderKind.Gmail);
        var leavingBin = from.Bin && gmail;
        foreach (var f in c.FolderList(accountId))
        {
            if (f.Role == from.Role || from.View is CoreView.Folder here && here.Id == f.Id || (f.Role == "all" && !leavingBin) || string.Equals(f.Name, SettingsFolder, StringComparison.OrdinalIgnoreCase)) continue;
            targets.Add(new MoveTarget(f.Name, f.Id));
        }
        // A Gmail message is moved by its labels: the target's goes on and the place it leaves goes off.
        // In Trash and Spam no label would take it out, so there only the folders are offered, and
        // All Mail among them.
        if (gmail && !from.Bin)
        {
            foreach (var v in c.Views(accountId))
                if (v.Role is null && v.View is CoreView.Label { Name: { } label } && !label.StartsWith('\\') && !(from.View is CoreView.Label here && here.Name == label))
                    targets.Add(new MoveTarget(v.Name, 0, label));
        }
        return targets;
    });
}
