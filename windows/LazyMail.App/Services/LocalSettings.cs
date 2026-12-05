using System.Text.Json;

namespace LazyMail;

// What belongs to this PC only and is never synced: window, tray, login and first-run state.
// The names are shared by the screens that read them.
static class LocalKeys
{
    public const string WindowX = "window.x";
    public const string WindowY = "window.y";
    public const string WindowWidth = "window.width";
    public const string WindowHeight = "window.height";
    public const string WindowMaximized = "window.maximized";
    public const string WindowLayout = "window.layout";
    public const string Tray = "tray";
    public const string StartAtLogin = "startAtLogin";
    public const string TrayHintShown = "trayHintShown";
    public const string FirstRunDone = "firstRunDone";
    public const string FirstRunStep = "firstRun.step";
    // The person's pending answer of section 23 step 2; the engine it names is set up as they answer.
    public const string FirstRunAi = "firstRun.ai";
    public const string FirstRunSetupFailed = "firstRun.setupFailed";
    public const string FirstRunAllowance = "firstRun.allowance";
    public const string FirstRunEngines = "firstRun.engines";
    public const string CrashReports = "crashReports";
    public const string ReadingPaneBelow = "readingPaneBelow";
    public const string Appearance = "appearance";
    public const string Language = "language";
    public const string PendingNotify = "pendingNotify";
    public const string AccentChoice = "accent";
    // Followed by hosted. and the account address: the person has seen who receives the mail
    // Organize sends through Alazy's hosted AI.
    public const string OrganizeNotice = "organize.notice.";
    // The same for the daily digest, which sends different mail.
    public const string DigestNotice = "digest.notice.";
}

sealed class LocalSettings
{
    readonly string path;
    readonly object gate = new();
    Dictionary<string, JsonElement> values = [];
    bool unread;

    public LocalSettings(string path)
    {
        this.path = path;
        Load();
    }

    public T Get<T>(string key, T fallback)
    {
        lock (gate)
        {
            if (!values.TryGetValue(key, out var element)) return fallback;
            try
            {
                return element.Deserialize<T>() ?? fallback;
            }
            catch (JsonException)
            {
                return fallback;
            }
        }
    }

    public void Set<T>(string key, T value)
    {
        lock (gate)
        {
            values[key] = JsonSerializer.SerializeToElement(value);
            if (unread) Reread();
            if (!unread) Save();
        }
    }

    // The file was locked when it was first read; what is on disk comes first, then what was set since.
    void Reread()
    {
        var set = values;
        values = [];
        Load();
        if (unread)
        {
            values = set;
            return;
        }
        foreach (var (key, element) in set) values[key] = element;
    }

    void Load()
    {
        unread = false;
        if (!File.Exists(path)) return;
        try
        {
            values = JsonSerializer.Deserialize<Dictionary<string, JsonElement>>(File.ReadAllBytes(path)) ?? [];
        }
        catch (JsonException)
        {
            // Keep the unreadable file for a look and start again with the defaults.
            try
            {
                File.Move(path, path + ".bad", true);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // A locked file: run with the defaults and write nothing until it can be read.
            unread = true;
        }
    }

    void Save()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            var temp = path + ".tmp";
            File.WriteAllBytes(temp, JsonSerializer.SerializeToUtf8Bytes(values));
            File.Move(temp, path, true);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // The value stays in memory and goes out with the next save.
        }
    }
}
