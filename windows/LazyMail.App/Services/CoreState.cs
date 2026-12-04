using uniffi.lazymail_core;

namespace LazyMail;

// What the screens show about the core, kept from its events. Used on the UI thread.
sealed class CoreState
{
    readonly Dictionary<string, string> needsSignIn = [];

    public IReadOnlyDictionary<string, string> NeedsSignIn => needsSignIn;
    public bool AiSignedOut { get; private set; }
    public bool LeaseHeld { get; private set; }

    public void Apply(CoreEvent e)
    {
        switch (e)
        {
            case CoreEvent.NeedsSignIn n:
                needsSignIn[n.AccountId] = n.Reason;
                break;
            // Mail that syncs says the account is signed in.
            case CoreEvent.FolderSynced s:
                needsSignIn.Remove(s.AccountId);
                break;
            case CoreEvent.AiSignedOut:
                AiSignedOut = true;
                break;
            case CoreEvent.LeaseChanged l:
                LeaseHeld = l.Held;
                break;
        }
    }

    public void SignedIn(string accountId) => needsSignIn.Remove(accountId);

    public void AiSignedIn() => AiSignedOut = false;
}
