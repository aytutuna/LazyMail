using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail;

enum PaneKind
{
    Header,
    Mailbox,
    Folder,
}

// One line of the folders pane. A header names a group and cannot be chosen.
sealed record PaneEntry(PaneKind Kind, string Name, Place? Place = null, uint Unread = 0, string? Address = null, ViewInfo? View = null, bool Editable = false)
{
    string Delimiter => View?.Delimiter is { Length: > 0 } d ? d : "/";

    // A folder inside another is drawn by its last part, set in from the edge.
    public int Depth => Kind == PaneKind.Folder ? Name.Split(Delimiter).Length - 1 : 0;

    public string Text => Kind == PaneKind.Folder ? Name[(Name.LastIndexOf(Delimiter, StringComparison.Ordinal) is var at and >= 0 ? at + Delimiter.Length : 0)..] : Name;

    public bool IsHeader => Kind == PaneKind.Header;

    // What a screen reader says, and what a UI test finds the line by.
    public override string ToString()
    {
        var name = Address is not null && Kind != PaneKind.Header ? $"{Text} ({Address})" : Text;
        return Unread > 0 ? $"{name}, {string.Format(Strings.Get("ListUnread"), Unread)}" : name;
    }
}

sealed record PaneLayout(List<PaneEntry> Entries, string ArchiveRole)
{
    // What an entry's view is called in the list's title.
    public string TitleOf(Place place)
    {
        if (place.IsSearch) return string.Format(Strings.Get("SearchTitle"), place.Search);
        var entry = Entries.FirstOrDefault(e => e.Place == place);
        return entry?.Text ?? Strings.Get("MailboxInbox");
    }
}

// The folders pane: the mailboxes of every account together, then each account's own folders and
// labels. With one account its folders follow the mailboxes under one heading.
static class FolderPane
{
    static readonly string[] Roles = ["inbox", "sent", "drafts", "archive", "trash", "junk"];

    public static PaneLayout Build(IReadOnlyList<(AccountInfo Account, ViewInfo[] Views)> accounts)
    {
        var entries = new List<PaneEntry>();
        // Gmail has no archive folder; its All Mail is where archived mail is.
        var archive = accounts.Any(a => a.Views.Any(v => v.Role == "archive")) || !accounts.Any(a => a.Views.Any(v => v.Role == "all")) ? "archive" : "all";
        var shown = new List<string>();
        if (accounts.Count > 1) entries.Add(new PaneEntry(PaneKind.Header, Strings.Get("PaneAllAccounts")));
        foreach (var wanted in Roles)
        {
            var role = wanted == "archive" ? archive : wanted;
            var held = accounts.Select(a => a.Views.FirstOrDefault(v => v.Role == role)).Where(v => v is not null).ToList();
            if (role != "inbox" && held.Count == 0) continue;
            shown.Add(role);
            entries.Add(new PaneEntry(PaneKind.Mailbox, Strings.Get(role == "all" ? "MailboxAll" : "Mailbox" + char.ToUpperInvariant(role[0]) + role[1..]), Place.OfRole(role), (uint)held.Sum(v => v!.Unread)));
        }
        foreach (var (account, views) in accounts)
        {
            var own = new List<PaneEntry>();
            var covered = new HashSet<string>();
            foreach (var view in views)
            {
                // With several accounts each lists everything it has; with one the mailboxes above are its own.
                var duplicate = accounts.Count == 1 && view.Role is { } r && shown.Contains(r) && covered.Add(r);
                if (duplicate || view.Role is null && IsSettingsView(view)) continue;
                var place = new Place(view.Role ?? "", account.Id, view.View);
                own.Add(new PaneEntry(PaneKind.Folder, view.Name, place, view.Unread, accounts.Count > 1 ? account.Address : null, view, IsEditable(view)));
            }
            if (own.Count == 0) continue;
            entries.Add(new PaneEntry(PaneKind.Header, accounts.Count > 1 ? account.Address : Strings.Get("PaneFolders")));
            entries.AddRange(own);
        }
        return new PaneLayout(entries, archive);
    }

    // What a typed name's '/' becomes on this account: the delimiter its server's folders nest by.
    public static string ForServer(string typed, IEnumerable<ViewInfo> views)
    {
        var delimiter = views.Select(v => v.Delimiter).FirstOrDefault(d => d is { Length: > 0 }) ?? "/";
        return typed.Replace("/", delimiter);
    }

    // What a delete says it takes along, from the counts the server gave.
    public static string DeleteBody(ViewInfo view, FolderHolds held)
    {
        if (view.View is CoreView.Label) return string.Format(Strings.Get("DeleteLabelBody"), view.Name, held.Messages);
        return held.Folders > 0
            ? string.Format(Strings.Get("DeleteFolderInsideBody"), view.Name, held.Messages, held.Folders)
            : string.Format(Strings.Get("DeleteFolderBody"), view.Name, held.Messages);
    }

    // Alazy's own settings folder, or the label that stands for it on Gmail.
    public const string SettingsFolder = "Alazy";

    public static bool IsSettings(string name) => string.Equals(name, SettingsFolder, StringComparison.OrdinalIgnoreCase);

    static bool IsSettingsView(ViewInfo view) => view.View switch
    {
        CoreView.Folder => IsSettings(view.Name),
        CoreView.Label l => IsSettings(l.Name),
        _ => false,
    };

    // The core refuses the special folders, Gmail's own labels and the settings folder; the pane does not offer them.
    public static bool IsEditable(ViewInfo view) => view.Role is null && view.View switch
    {
        CoreView.Folder => !IsSettings(view.Name),
        CoreView.Label l => !l.Name.StartsWith('\\') && !IsSettings(l.Name),
        _ => false,
    };
}
