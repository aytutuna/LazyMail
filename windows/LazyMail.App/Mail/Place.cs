using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail;

// What the list shows: a role across every account (Inbox, Sent and so on), one view of one
// account (a folder or a Gmail label), or the hits of a search.
sealed record Place(string Role, string? AccountId = null, CoreView? View = null, string? Search = null)
{
    public static Place OfRole(string role) => new(role);

    public static Place Hits(string text) => new("", Search: text);

    public bool IsSearch => Search is not null;

    // The Trash and Junk list deleted mail, which an action there treats as such.
    public bool Bin => Role is "trash" or "junk";

    // The view of an account that this place stands for, or none when the account has no such view.
    public CoreView? ViewIn(Core core, string accountId)
    {
        if (IsSearch) return null;
        if (View is not null) return accountId == AccountId ? View : null;
        return core.RoleView(accountId, Role);
    }
}
