using uniffi.lazymail_core;

namespace LazyMail;

abstract record Alert
{
    public sealed record NewMail(string Address, uint Count) : Alert;

    public sealed record RuleMatched(string Rule, string From, string Subject) : Alert;
}

// What a toast is shown for while Alazy runs: new mail in an account that notifies, and mail a rule
// asked to be told about.
sealed class Alerts(
    Func<string, Task<string?>> addressOf,
    NotifyDefaults notify,
    Func<Task<Dictionary<string, string>?>> synced)
{
    // An account whose first download is still coming in says nothing about it.
    readonly HashSet<string> quiet = [];

    public void Quiet(string accountId)
    {
        lock (quiet) quiet.Add(accountId);
    }

    public async Task<Alert?> For(CoreEvent e)
    {
        switch (e)
        {
            case CoreEvent.NewMail n:
                bool first;
                lock (quiet) first = quiet.Remove(n.AccountId);
                if (first || n.Count == 0 || await addressOf(n.AccountId) is not { } address) return null;
                var effective = notify.Effective(SyncedKeys.NotifyAccount(address), await synced());
                return Notify.Parse(effective) == Notify.All ? new Alert.NewMail(address, n.Count) : null;
            case CoreEvent.RuleNotice r:
                var on = SettingValue.Bool((await synced())?.GetValueOrDefault(SyncedKeys.NotifyRules), true);
                return on ? new Alert.RuleMatched(r.RuleName, r.From, r.Subject) : null;
            default:
                return null;
        }
    }
}
