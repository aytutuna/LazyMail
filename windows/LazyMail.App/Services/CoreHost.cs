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

    public CoreState State { get; } = new();

    // Raised on the UI thread, after State has taken the event in.
    public event Action<CoreEvent>? Event;

    CoreHost(Core core) => this.core = core;

    public static Task<CoreHost> Open(string dataDir, WrappingKey key, TokenProvider tokens, Action<Action> post) =>
        Task.Run(() =>
        {
            var core = new Core(dataDir, Environment.MachineName, key, tokens);
            var host = new CoreHost(core);
            core.SetLazyAccount(new SignedOutLazyAccount());
            core.SetListener(new EventRelay(post, host.Deliver));
#if FIXTURE
            FixtureLaunch.Apply(core);
#endif
            core.StartSync();
            return host;
        });

    void Deliver(CoreEvent e)
    {
        State.Apply(e);
        Event?.Invoke(e);
    }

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
