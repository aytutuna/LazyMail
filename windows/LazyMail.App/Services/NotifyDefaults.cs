namespace LazyMail;

// Question 13's notification default for a new account. It waits on this PC until the settings sync is
// ready and goes out once, whichever screen added the account.
sealed class NotifyDefaults(LocalSettings local, Func<Task<Dictionary<string, string>?>> synced, Func<string, string, Task> write)
{
    readonly SemaphoreSlim one = new(1, 1);

    public async Task Add(string address, int accountsBefore)
    {
        await one.WaitAsync();
        try
        {
            var pending = local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []);
            pending[SyncedKeys.NotifyAccount(address)] = Notify.ForNewAccount(accountsBefore);
            local.Set(LocalKeys.PendingNotify, pending);
        }
        finally
        {
            one.Release();
        }
        await Flush();
    }

    // What the account notifies as: the synced value, else the default still waiting on this PC
    // for the sync to become ready, else quiet.
    public string? Effective(string key, IReadOnlyDictionary<string, string>? synced)
    {
        if (synced?.GetValueOrDefault(key) is { } value) return value;
        return local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []).GetValueOrDefault(key);
    }

    // Run inside the settings write queue: a value that arrived since the check is not overwritten.
    public static void SetIfUnset(Func<string, string?> get, Action<string, string> set, string key, string value)
    {
        if (get(key) is null) set(key, value);
    }

    public async Task Flush()
    {
        await one.WaitAsync();
        try
        {
            var pending = local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []);
            if (pending.Count == 0 || await synced() is not { } values) return;
            foreach (var (key, value) in Notify.Unset(values, pending)) await write(key, value);
            // Only what was written goes; an account added meanwhile keeps its entry.
            var left = local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []);
            foreach (var key in pending.Keys) left.Remove(key);
            local.Set(LocalKeys.PendingNotify, left);
        }
        finally
        {
            one.Release();
        }
    }
}
