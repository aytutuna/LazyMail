using System.Globalization;
using uniffi.lazymail_core;

namespace LazyMail;

// What the first download shows: the folders being read, the Inbox first, with how far each has
// come, how fast, and how long is left; and the accounts a provider has slowed down.
sealed class DownloadStatus
{
    readonly Dictionary<(string Account, string Folder), CoreEvent.Progress> running = [];
    readonly Dictionary<string, long> limited = [];

    public bool Active => running.Count > 0 || limited.Count > 0;

    // Whether the event changed what is shown.
    public bool Apply(CoreEvent e)
    {
        switch (e)
        {
            // Any word of an account's download means the provider let it go on.
            case CoreEvent.Progress p when p.Total > 0 && p.Done < p.Total:
                running[(p.AccountId, p.Folder)] = p;
                limited.Remove(p.AccountId);
                return true;
            case CoreEvent.Progress p:
                return limited.Remove(p.AccountId) | running.Remove((p.AccountId, p.Folder));
            case CoreEvent.FolderSynced s:
                return limited.Remove(s.AccountId) | running.Remove((s.AccountId, s.Folder));
            case CoreEvent.FolderFailed f:
                return running.Remove((f.AccountId, f.Folder));
            // A download that stops for a sign-in sends no final word of its own.
            case CoreEvent.NeedsSignIn n:
                var stopped = running.Keys.Where(k => k.Account == n.AccountId).ToList();
                foreach (var key in stopped) running.Remove(key);
                return limited.Remove(n.AccountId) | (stopped.Count > 0);
            case CoreEvent.DownloadLimit l:
                limited[l.AccountId] = l.ResumeAt;
                return true;
        }
        return false;
    }

    // The folders in the order they are read: the Inbox, then by name.
    public IEnumerable<CoreEvent.Progress> Folders => running.Values
        .OrderBy(p => IsInbox(p.Folder) ? 0 : 1)
        .ThenBy(p => p.Folder, StringComparer.OrdinalIgnoreCase);

    public IEnumerable<(string Account, DateTimeOffset ResumeAt)> Limits => limited.Select(l => (l.Key, DateTimeOffset.FromUnixTimeSeconds(l.Value)));

    static bool IsInbox(string folder) => string.Equals(folder, "INBOX", StringComparison.OrdinalIgnoreCase);

    public static string FolderName(string folder) => IsInbox(folder) ? Strings.Get("MailboxInbox") : folder;

    // "Inbox: 1,200 of 4,000, 35 a second, about 2 minutes left"
    public static string Line(CoreEvent.Progress p, CultureInfo culture)
    {
        var text = string.Format(culture, Strings.Get("DownloadFolder"), FolderName(p.Folder), p.Done, p.Total);
        if (p.PerSecond >= 1) text += ", " + string.Format(culture, Strings.Get("DownloadRate"), Math.Round(p.PerSecond));
        if (p.RemainingSeconds is { } left) text += ", " + TimeLeft(left);
        return text;
    }

    public static string TimeLeft(ulong seconds) => seconds switch
    {
        < 60 => Strings.Get("DownloadLeftSoon"),
        < 3600 => string.Format(Strings.Get("DownloadLeftMinutes"), (seconds + 30) / 60),
        _ => string.Format(Strings.Get("DownloadLeftHours"), seconds / 3600, seconds % 3600 / 60),
    };
}
