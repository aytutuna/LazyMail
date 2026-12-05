using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using uniffi.lazymail_core;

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

    const int OpenCommand = 1, CheckCommand = 2, QuitCommand = 3;

    private MainWindow? window;
    private Window? stopped;
    private CoreHost? host;
    private LocalSettings? settings;
    private TrayIcon? tray;

    // Closing the window hides it while the tray icon is there.
    internal bool HidesToTray => tray is not null;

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
        InitializeComponent();
        Running = this;
    }

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        var queue = DispatcherQueue.GetForCurrentThread();
        var settings = new LocalSettings(AppData.SettingsFile);
        this.settings = settings;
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
        this.host = host;
#if FIXTURE
        var demo = await Fixture.Prepare(host);
#endif
        Appearance.Apply(Appearance.Current(settings));
        Automation = new AutomationRunner(host, queue);
        var accounts = await host.Read(core => core.Accounts());
        var saved = settings.Get(LocalKeys.FirstRunDone, false) ? nameof(FirstRunStep.Done) : settings.Get<string?>(LocalKeys.FirstRunStep, null);
        var state = accounts.Length > 0 ? await host.Read(core => core.SettingsState()) : SettingsState.NoSyncAccount;
        var firstRun = FirstRunFlow.Open(saved, settings.Get<string?>(LocalKeys.FirstRunAi, null), accounts.FirstOrDefault()?.Id, state, flow =>
        {
            settings.Set(LocalKeys.FirstRunStep, flow.Step.ToString());
            settings.Set(LocalKeys.FirstRunAi, flow.Ai.ToString());
            settings.Set(LocalKeys.FirstRunSetupFailed, flow.Marks.SetupFailed);
            settings.Set(LocalKeys.FirstRunAllowance, flow.AllowanceApplied);
            settings.Set(LocalKeys.FirstRunEngines, flow.EnginesPointed);
            if (!flow.Active) settings.Set(LocalKeys.FirstRunDone, true);
        }, new FirstRunMarks(settings.Get(LocalKeys.FirstRunSetupFailed, false), settings.Get(LocalKeys.FirstRunAllowance, false), settings.Get(LocalKeys.FirstRunEngines, false)));
        window = new MainWindow(host, settings, firstRun);
        async void Announce(CoreEvent e)
        {
            try
            {
                if (await host.Alerts.For(e) is { } alert) Toasts.Show(alert);
            }
            catch (Exception)
            {
                // Toasts are best effort: the account may have gone, or the core may be closing.
            }
        }
        window.Closed += (_, _) =>
        {
            host.Event -= Announce;
            ThreadWindow.CloseAll();
            tray?.Dispose();
            Toasts.Stop();
            host.Dispose();
        };
        Toasts.Start(Show);
        host.Event += Announce;
        UseTray(settings.Get(LocalKeys.Tray, true));
        // Written again, so a moved or updated copy is the one that starts.
        if (settings.Get(LocalKeys.StartAtLogin, false))
        {
            try
            {
                UseStartAtLogin(true);
            }
            catch (Exception e) when (e is UnauthorizedAccessException or System.Security.SecurityException)
            {
                // A locked Run key keeps what the last write left there, and must not stop the app from starting.
            }
        }
        // A start at login stays in the tray; with no tray there would be nothing to open it from.
        if (tray is null || !Environment.GetCommandLineArgs().Contains(StartAtLogin.TrayArgument)) window.Activate();
#if FIXTURE
        Fixture.ShowTools(host, demo);
#endif
        // After the window: loading a model that is installed reads all of it.
        await ResumeFirstRun(host, firstRun);
        await ResumeModel(host);
    }

    // What a restart can have cut short: the cloud allowance is written after the step is saved, and
    // a model that arrived while the app was closed still has to be pointed at.
    static async Task ResumeFirstRun(CoreHost host, FirstRunFlow flow)
    {
        if (!flow.Active) return;
        try
        {
            await flow.ApplyAfterAccount((id, on) => host.Write(SettingsSection.AiQueue, core => core.AiSetAccountAllowsCloud(id, on)));
            await FirstRunModel.State(host, flow);
        }
        catch (CoreException)
        {
            // The first run shows what is missing once its screens read the core again.
        }
    }

    // The built-in model is not loaded again by the core after a restart, whatever the first run's state.
    static async Task ResumeModel(CoreHost host)
    {
        try
        {
            await FirstRunModel.Resume(host);
        }
        catch (CoreException)
        {
            // Reading the models failed; the AI page shows them again when opened.
        }
    }

    internal void UseTray(bool on)
    {
        if (on && tray is null)
        {
            tray = new TrayIcon(Strings.Get("AppName"), Appearance.Current(settings!).Light,
                [(OpenCommand, Strings.Get("TrayOpen")), (CheckCommand, Strings.Get("TrayCheck")), (QuitCommand, Strings.Get("TrayQuit"))],
                RunCommand);
        }
        else if (!on && tray is not null)
        {
            tray.Dispose();
            tray = null;
            // A window hidden to the tray would have no way back; a visible one stays under Settings.
            if (window is { } w)
            {
                w.DispatcherQueue.TryEnqueue(() =>
                {
                    if (!w.AppWindow.IsVisible) w.BringForward();
                });
            }
        }
    }

    internal static void UseStartAtLogin(bool on) => StartAtLogin.Default().Set(on, Environment.ProcessPath!);

    // The first time the window goes to the tray, say where the app went.
    internal void HiddenToTray()
    {
        if (settings!.Get(LocalKeys.TrayHintShown, false)) return;
        if (Toasts.Show(Strings.Get("AppName"), Strings.Get("TrayHint"))) settings.Set(LocalKeys.TrayHintShown, true);
    }

    // The new copy waits for this process to exit (RestartArguments) before it takes over.
    internal void Restart()
    {
        var info = new System.Diagnostics.ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false };
        foreach (var arg in RestartArguments.ForNewCopy(Environment.GetCommandLineArgs().Skip(1), Environment.ProcessId))
            info.ArgumentList.Add(arg);
        System.Diagnostics.Process.Start(info);
        window?.Quit();
    }

    void RunCommand(int command)
    {
        switch (command)
        {
            case OpenCommand:
                Show();
                break;
            case CheckCommand:
                _ = CheckMail();
                break;
            case QuitCommand:
                window?.Quit();
                break;
        }
    }

    // A click while a check is still running adds nothing: the sync waits for the whole download.
    int checking;

    async Task CheckMail()
    {
        if (Interlocked.Exchange(ref checking, 1) == 1) return;
        try
        {
            // Not on an account's write lane, where a long sync would hold up its rules and Organize.
            var accounts = await host!.Read(c => c.Accounts());
            await Task.WhenAll(accounts.Select(a => host.Read(c => c.SyncNow(a.Id))));
        }
        catch (CoreException)
        {
            // A failed account says so through its own events.
        }
        finally
        {
            Interlocked.Exchange(ref checking, 0);
        }
    }

    internal void Show() => (window?.DispatcherQueue ?? stopped?.DispatcherQueue)?.TryEnqueue(() =>
    {
        if (window is not null) window.BringForward();
        else stopped?.Activate();
    });
}
