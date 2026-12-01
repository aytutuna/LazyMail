namespace LazyMail;

static class AppData
{
    // The variable rather than the known folder, so a test run can point the app at a folder of its own.
    public static readonly string Root = Path.Combine(Environment.GetEnvironmentVariable("LOCALAPPDATA")!, "Alazy");

    // The key is named after the folder it protects, so another data folder has a key of its own.
    public static string KeyTarget => "Alazy:" + Root;

    public static readonly string CoreDir = Path.Combine(Root, "core");
    public static readonly string SettingsFile = Path.Combine(Root, "device.json");
    public static readonly string WebViewDir = Path.Combine(Root, "webview");

    public static bool CoreHasData() =>
        Directory.Exists(CoreDir) && Directory.EnumerateFileSystemEntries(CoreDir).Any();
}
