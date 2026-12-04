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

    // Runs the automation pass for the person's accounts while the app is open.
    internal AutomationRunner? Automation { get; private set; }

    private MainWindow? window;
    private Window? stopped;

    public App()
    {
#if SHOTS
        // For screenshots; otherwise the theme follows Windows. Windows only takes it before the XAML loads.
        switch (Environment.GetEnvironmentVariable("ALAZY_THEME"))
        {
            case "light": RequestedTheme = ApplicationTheme.Light; break;
            case "dark": RequestedTheme = ApplicationTheme.Dark; break;
        }
#endif
#if FIXTURE
        // The check script prints this when the app dies, since a crash leaves nothing else to read.
        var note = Path.Combine(Path.GetTempPath(), "alazy-crash.txt");
        UnhandledException += (_, e) => File.AppendAllText(note, "UNHANDLED " + e.Exception + Environment.NewLine);
        var writing = false;
        AppDomain.CurrentDomain.FirstChanceException += (_, e) =>
        {
            if (writing) return;
            writing = true;
            try { File.AppendAllText(note, "FIRST " + e.Exception + Environment.NewLine); } finally { writing = false; }
        };
#endif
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
#if FIXTURE
        var demo = await Fixture.Prepare(host);
#endif
        Appearance.Apply(Appearance.Current(settings));
        Automation = new AutomationRunner(host, queue);
        window = new MainWindow(host, settings);
        window.Closed += (_, _) =>
        {
            ThreadWindow.CloseAll();
            host.Dispose();
        };
        window.Activate();
#if FIXTURE
        Fixture.ShowTools(host, demo);
#endif
    }

    internal void Show() => (window?.DispatcherQueue ?? stopped?.DispatcherQueue)?.TryEnqueue(() =>
    {
        if (window is not null) window.BringForward();
        else stopped?.Activate();
    });
}
