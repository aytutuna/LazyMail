using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;

namespace LazyMail;

public partial class App : Application
{
    // The running copy, for a second launch to bring forward.
    internal static App? Running { get; private set; }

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
        if (settings.Get(LocalKeys.Language, "") is { Length: > 0 } language)
            Microsoft.Windows.Globalization.ApplicationLanguages.PrimaryLanguageOverride = language;
        CoreHost host;
        try
        {
            host = await Task.Run(() =>
            {
                var key = DeviceKey.Open(new CredentialVault(AppData.KeyTarget), AppData.CoreHasData());
                return CoreHost.Open(AppData.CoreDir, key, new MicrosoftTokens(), post => queue.TryEnqueue(() => post()));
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
