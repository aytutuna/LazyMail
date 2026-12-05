using uniffi.lazymail_core;

namespace LazyMail;

// App-wide settings kept in the sync account's settings folder, so every device sees the same.
// What belongs to one PC only is in LocalKeys.
static class SyncedKeys
{
    public const string Conversations = "mail.conversations";
    public const string MarkRead = "mail.markRead";
    public const string WriteFormat = "mail.writeFormat";
    public const string PastePlain = "mail.pastePlain";
    public const string NotifyRules = "notify.rules";
    const string NotifyAccountPrefix = "notify.account.";
    const string WriteFormatAccountPrefix = "mail.writeFormat.account.";

    // By address: the core's account ids are made up per device, so another PC would not find the setting.
    public static string NotifyAccount(string address) => NotifyAccountPrefix + address.ToLowerInvariant();

    // One account can write in another format than the app-wide setting; absent or "default" follows it.
    public static string WriteFormatAccount(string address) => WriteFormatAccountPrefix + address.ToLowerInvariant();

    public static bool IsSynced(string key) =>
        key is Conversations or MarkRead or WriteFormat or PastePlain or NotifyRules
        || key.StartsWith(NotifyAccountPrefix, StringComparison.Ordinal)
        || key.StartsWith(WriteFormatAccountPrefix, StringComparison.Ordinal);
}

// What the inbox takes from the synced Mail settings; a missing store gives the defaults.
static class MailPrefs
{
    public static bool Conversations(IReadOnlyDictionary<string, string>? values) =>
        SettingValue.Bool(values?.GetValueOrDefault(SyncedKeys.Conversations), true);

    public static string MarkRead(IReadOnlyDictionary<string, string>? values) =>
        LazyMail.MarkRead.Parse(values?.GetValueOrDefault(SyncedKeys.MarkRead));

    // The format new messages from this account start in: its own setting, else the app-wide one.
    public static string WriteFormat(IReadOnlyDictionary<string, string>? values, string address)
    {
        var own = values?.GetValueOrDefault(SyncedKeys.WriteFormatAccount(address));
        if (own is "rich" or "plain") return own;
        return values?.GetValueOrDefault(SyncedKeys.WriteFormat) == "plain" ? "plain" : "rich";
    }
}

static class MarkRead
{
    public const string Delay = "delay";
    public const string Now = "now";
    public const string Never = "never";

    public static string Parse(string? value) => value is Now or Never ? value : Delay;
}

static class Notify
{
    public const string All = "all";
    public const string None = "none";

    // Question 13: the first account notifies, accounts added later stay quiet until the person switches them on.
    // The value is written when the account is added, so removing an account never changes another's.
    public static string ForNewAccount(int accountsBefore) => accountsBefore == 0 ? All : None;

    public static string Parse(string? value) => value is All ? All : None;

    // The wanted defaults, by synced key, for the accounts that have no value yet. A value that is
    // already there may come from another PC and is left alone.
    public static Dictionary<string, string> Unset(IReadOnlyDictionary<string, string> synced, IReadOnlyDictionary<string, string> wanted) =>
        wanted.Where(w => !synced.ContainsKey(w.Key)).ToDictionary(w => w.Key, w => w.Value);
}

static class SettingValue
{
    public static bool Bool(string? value, bool fallback) =>
        value switch { "true" => true, "false" => false, _ => fallback };

    public static string Text(bool value) => value ? "true" : "false";
}

// What the Devices section offers in each state of the settings sync.
readonly record struct DevicesView(
    string Message,
    bool ListsDevices,
    bool CanSetUp,
    bool CanJoin,
    bool CanRecover,
    bool CanStartNewKey,
    bool CanChangeDevices)
{
    public static DevicesView For(SettingsState state) => state switch
    {
        SettingsState.NoSyncAccount => new("DevicesNoSyncAccount", false, false, false, false, false, false),
        SettingsState.NoKey => new("DevicesNoKey", false, true, true, true, true, false),
        SettingsState.NeedsRejoin => new("DevicesNeedsRejoin", false, false, true, true, true, false),
        SettingsState.KeyConflict => new("DevicesKeyConflict", true, false, false, true, true, false),
        _ => new("DevicesReady", true, false, false, false, false, true),
    };
}

// Letting a new device in takes two steps a while apart: the offer goes out first, and the code can be
// read out only after the new device has pulled the offer and answered it.
sealed class JoinProgress(Func<string, Task> offer, Func<string, Task<string?>> code, Func<Task<IEnumerable<string>>> listed)
{
    readonly List<string> waiting = [];

    public bool Waiting(string nonce) => waiting.Contains(nonce);

    public bool AnyWaiting => waiting.Count > 0;

    public async Task Allow(string nonce)
    {
        await offer(nonce);
        if (!waiting.Contains(nonce)) waiting.Add(nonce);
    }

    public void Forget(string nonce) => waiting.Remove(nonce);

    // Back on the list, for a code that could not be shown yet.
    public void Restore(string nonce)
    {
        if (!waiting.Contains(nonce)) waiting.Add(nonce);
    }

    // A request that has left the folder, answered by another device or expired, is not waited for any more.
    public void Retain(IEnumerable<string> listed) => waiting.RemoveAll(n => !listed.Contains(n));

    // The requests whose new device has answered, with the code to read out. They stop waiting.
    public async Task<List<(string Nonce, string Code)>> Answered()
    {
        var found = new List<(string, string)>();
        foreach (var nonce in waiting.ToList())
        {
            string? shown;
            try
            {
                shown = await code(nonce);
            }
            catch (CoreException e) when (e is CoreException.NotFound or CoreException.Invalid or CoreException.Sync)
            {
                // The core reports a request that has left the folder as a Sync error ("no such join
                // request"), but a dropped connection comes as one too: only the list can tell them apart.
                if (await Gone(nonce)) waiting.Remove(nonce);
                continue;
            }
            if (shown is null) continue;
            waiting.Remove(nonce);
            found.Add((nonce, shown));
        }
        return found;
    }

    async Task<bool> Gone(string nonce)
    {
        try
        {
            return !(await listed()).Contains(nonce);
        }
        catch (CoreException)
        {
            return false;
        }
    }
}
