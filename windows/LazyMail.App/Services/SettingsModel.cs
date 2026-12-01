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

    // By address: the core's account ids are made up per device, so another PC would not find the setting.
    public static string NotifyAccount(string address) => NotifyAccountPrefix + address.ToLowerInvariant();

    public static bool IsSynced(string key) =>
        key is Conversations or MarkRead or WriteFormat or PastePlain or NotifyRules
        || key.StartsWith(NotifyAccountPrefix, StringComparison.Ordinal);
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

    // The first account notifies, accounts added later stay quiet until the person switches them on.
    public static string Parse(string? value, int accountIndex) =>
        value is All or None ? value : accountIndex == 0 ? All : None;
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
        SettingsState.NeedsRejoin => new("DevicesNeedsRejoin", false, false, true, true, false, false),
        SettingsState.KeyConflict => new("DevicesKeyConflict", true, false, false, true, true, false),
        _ => new("DevicesReady", true, false, false, false, false, true),
    };
}
