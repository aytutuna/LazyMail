using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;

namespace LazyMail;

public partial class App : Application
{
    // The running copy, for a second launch to bring forward.
    internal static App? Running { get; private set; }

    [System.Runtime.InteropServices.DllImport("kernel32.dll")]
    static extern int GetCurrentPackageFullName(ref int length, System.Text.StringBuilder? name);

    // 15700 is APPMODEL_ERROR_NO_PACKAGE.
    static bool IsPackaged()
    {
        var length = 0;
        return GetCurrentPackageFullName(ref length, null) != 15700;
    }

    private MainWindow? window;
    private Window? stopped;

    public App()
    {
        InitializeComponent();
        Running = this;
    }

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        var queue = DispatcherQueue.GetForCurrentThread();
        var settings = new LocalSettings(AppData.SettingsFile);
        // A packaged copy keeps the override between launches, so an empty choice has to clear it.
        // An unpackaged one has nothing to clear, and the setting is left alone there when empty.
        var language = settings.Get(LocalKeys.Language, "");
        if (language.Length > 0 || IsPackaged())
            Microsoft.Windows.Globalization.ApplicationLanguages.PrimaryLanguageOverride = language;
        CoreHost host;
        try
        {
            host = await Task.Run(() =>
            {
                var key = DeviceKey.Open(new CredentialVault(AppData.KeyTarget), AppData.CoreHasData());
                return CoreHost.Open(AppData.CoreDir, key, new MicrosoftTokens(), settings, post => queue.TryEnqueue(() => post()));
            });
        }
        catch (LostKeyException)
        {
            stopped = new LostKeyWindow("LostKeyTitle", "LostKeyBody");
            stopped.Activate();
            return;
        }
        catch (Exception)
        {
            stopped = new LostKeyWindow("StartFailedTitle", "StartFailedBody");
            stopped.Activate();
            return;
        }
        window = new MainWindow(host, settings);
        window.Closed += (_, _) => host.Dispose();
        window.Activate();
    }

    internal void Show() => (window?.DispatcherQueue ?? stopped?.DispatcherQueue)?.TryEnqueue(() =>
    {
        if (window is not null) window.BringForward();
        else stopped?.Activate();
    });
}
