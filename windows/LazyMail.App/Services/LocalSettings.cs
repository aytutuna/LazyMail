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
    public const string Tray = "tray";
    public const string StartAtLogin = "startAtLogin";
    public const string FirstRunDone = "firstRunDone";
    public const string ReadingPaneBelow = "readingPaneBelow";
}

sealed class LocalSettings
{
    readonly string path;
    readonly object gate = new();
    Dictionary<string, JsonElement> values = [];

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
            Save();
        }
    }

    void Load()
    {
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
            // A locked file: run with the defaults and leave it alone.
        }
    }

    void Save()
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        var temp = path + ".tmp";
        File.WriteAllBytes(temp, JsonSerializer.SerializeToUtf8Bytes(values));
        File.Move(temp, path, true);
    }
}
