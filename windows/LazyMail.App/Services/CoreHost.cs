using uniffi.lazymail_core;

namespace LazyMail;

sealed class CoreHost : IDisposable
{
    // Until the Lazy account is signed in, hosted AI asks for it through the core's AiSignedOut event.
    sealed class SignedOutLazyAccount : LazyAccountTokens
    {
        public string BearerToken() => throw new TokenFailure.InteractionRequired();
    }

    readonly Core core;
    readonly AccountQueue writes = new();

    // The settings folder takes its writes one at a time, in the order asked.
    public const string SettingsQueue = "settings";

    public CoreState State { get; } = new();

    // Raised on the UI thread, after State has taken the event in.
    public event Action<CoreEvent>? Event;

    public NotifyDefaults Notify { get; }

    public Alerts Alerts { get; }

    // Offers waiting for the new device's answer outlive the Settings window, so they are kept per app run.
    public JoinProgress Join { get; }

    // Models being downloaded now. A download goes on when Settings closes, so the set outlives the page.
    public HashSet<string> Downloading { get; } = [];

    // Goes up each time a download ends, so a check made before one is not taken for one made after.
    public int DownloadsEnded { get; private set; }

    public void EndDownload(string id)
    {
        Downloading.Remove(id);
        DownloadsEnded++;
    }

    public ModelFetch ModelFetch { get; } = new();

    // Fed before the window exists, so a sync that started with the core is not missed.
    public DownloadWatch Download { get; } = new();

    CoreHost(Core core, LocalSettings local)
    {
        this.core = core;
        Join = new(
            nonce => Write(SettingsQueue, c => c.OfferJoin(nonce)),
            nonce => Read(c => c.JoinCode(nonce)),
            async () => (await Read(c => c.JoinRequests())).Select(r => r.Nonce));
        // The check runs in the queue, after any write the person made while the defaults were being worked out.
        Notify = new(local, SyncedValues, (k, v) => SetIfUnset(writes, core.Setting, core.SetSetting, k, v));
        Alerts = new(
            async id => (await Read(c => c.Accounts())).FirstOrDefault(a => a.Id == id)?.Address,
            Notify,
            SyncedValues);
    }

    public static Task<CoreHost> Open(string dataDir, WrappingKey key, TokenProvider tokens, LocalSettings local, Action<Action> post) =>
        Task.Run(() =>
        {
            var core = new Core(dataDir, Environment.MachineName, key, tokens);
            var host = new CoreHost(core, local);
            core.SetLazyAccount(new SignedOutLazyAccount());
            core.SetListener(new EventRelay(post, host.Deliver));
#if FIXTURE
            FixtureLaunch.Apply(core);
#endif
            core.StartSync();
            _ = host.Flush();
            return host;
        });

    // A failed flush leaves the pending defaults on this PC for the next event to send.
    async Task Flush()
    {
        try
        {
            await Notify.Flush();
        }
        catch (CoreException)
        {
        }
    }

    void Deliver(CoreEvent e)
    {
        State.Apply(e);
        Download.Apply(e);
        Event?.Invoke(e);
        // The lease is taken once the settings sync is ready, so it also marks a join that finished.
        if (e is CoreEvent.SettingsChanged or CoreEvent.LeaseChanged) _ = Flush();
    }

    // The synced settings by key, or null while the settings sync is not ready.
    public async Task<Dictionary<string, string>?> SyncedValues()
    {
        if (await Read(c => c.SettingsState()) != SettingsState.Ready) return null;
        var entries = await Read(c => c.Settings());
        return entries.ToDictionary(e => e.Key, e => e.Value);
    }

    internal static Task SetIfUnset(AccountQueue writes, Func<string, string?> get, Action<string, string> set, string key, string value) =>
        writes.Run(SettingsQueue, () =>
        {
            NotifyDefaults.SetIfUnset(get, set, key, value);
            return 0;
        });

    public Task<T> Read<T>(Func<Core, T> call) => Task.Run(() => call(core));

    public Task Read(Action<Core> call) => Task.Run(() => call(core));

    public Task<T> Write<T>(string accountId, Func<Core, T> call) => writes.Run(accountId, () => call(core));

    public Task Write(string accountId, Action<Core> call) => writes.Run(accountId, () =>
    {
        call(core);
        return 0;
    });

    public void Dispose()
    {
        core.StopSync();
        core.Dispose();
    }
}
