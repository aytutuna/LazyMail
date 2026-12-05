using Microsoft.Win32;

namespace LazyMail;

// The value in HKCU's Run key that starts Alazy when the person signs in to Windows.
sealed class StartAtLogin(string runKey)
{
    const string ValueName = "Alazy";

    // Given on the command line of a start at login; with the tray on the window then stays hidden.
    public const string TrayArgument = "--tray";

    // A test run names a key of its own through the variable, so the real Run value is never written.
    public static StartAtLogin Default() =>
        new(Environment.GetEnvironmentVariable("ALAZY_RUN_KEY") is { Length: > 0 } key ? key : @"Software\Microsoft\Windows\CurrentVersion\Run");

    public string? Command()
    {
        using var key = Registry.CurrentUser.OpenSubKey(runKey);
        return key?.GetValue(ValueName) as string;
    }

    public void Set(bool on, string exe)
    {
        if (on)
        {
            using var key = Registry.CurrentUser.CreateSubKey(runKey);
            key.SetValue(ValueName, $"\"{exe}\" {TrayArgument}");
            return;
        }
        using var existing = Registry.CurrentUser.OpenSubKey(runKey, true);
        existing?.DeleteValue(ValueName, false);
    }
}
