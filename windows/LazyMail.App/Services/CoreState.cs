using uniffi.lazymail_core;

namespace LazyMail;

// What the screens show about the core, kept from its events. Used on the UI thread.
sealed class CoreState
{
    readonly Dictionary<string, string> needsSignIn = [];

    public IReadOnlyDictionary<string, string> NeedsSignIn => needsSignIn;
    public bool AiSignedOut { get; private set; }
    public bool LeaseHeld { get; private set; }

    // Messages a rule asked to tell the person about, newest first, until Today's card is dismissed.
    public IReadOnlyList<CoreEvent.RuleNotice> RuleNotices => ruleNotices;
    readonly List<CoreEvent.RuleNotice> ruleNotices = [];
    const int RuleNoticesKept = 20;

    public void Apply(CoreEvent e)
    {
        switch (e)
        {
            case CoreEvent.RuleNotice r:
                ruleNotices.Insert(0, r);
                if (ruleNotices.Count > RuleNoticesKept) ruleNotices.RemoveAt(RuleNoticesKept);
                break;
            case CoreEvent.NeedsSignIn n:
                needsSignIn[n.AccountId] = n.Reason;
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

    public void ClearRuleNotices() => ruleNotices.Clear();
}
