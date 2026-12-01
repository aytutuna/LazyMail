using uniffi.lazymail_core;

namespace LazyMail;

// Asks the core for an automation pass after an account's mail arrives and on a timer. The core
// decides whether this computer may do the work and whether to use a model, so a pass is asked
// for freely; the answer says why one did nothing and when to ask again.
sealed class AutomationScheduler(
    Func<string, Task<AutomationReport>> pass,
    Func<Task<IReadOnlyList<string>>> accounts,
    Action<TimeSpan, Action> later)
{
    readonly object gate = new();
    readonly HashSet<string> running = [];
    readonly HashSet<string> again = [];
    readonly HashSet<string> waiting = [];

    // Raised on the thread the pass finished on.
    public event Action<string, AutomationReport>? Passed;

    public Task MailArrived(string accountId) => Start(accountId);

    public async Task Tick() => await Task.WhenAll((await accounts()).Select(Start));

    async Task Start(string accountId)
    {
        lock (gate)
        {
            if (!running.Add(accountId))
            {
                again.Add(accountId);
                return;
            }
        }
        AutomationReport? report = null;
        try
        {
            report = await pass(accountId);
        }
        catch (Exception)
        {
            // The account needs a sign-in, the server is away or the core failed; the diagnostic
            // log has it and the next arrival or tick tries again. Nothing waits on this task, so
            // an error left here would go unseen and leave the account marked as running.
        }
        bool repeat;
        lock (gate)
        {
            running.Remove(accountId);
            repeat = again.Remove(accountId);
        }
        if (report is not null) Passed?.Invoke(accountId, report);
        var wait = report?.Stopped switch
        {
            AutomationStop.Debounced d => d.RetryAfterSeconds,
            AutomationStop.Busy b => b.RetryAfterSeconds,
            _ => 0u,
        };
        if (wait > 0) Retry(accountId, TimeSpan.FromSeconds(wait + 1));
        else if (repeat) await Start(accountId);
    }

    // One retry waits at a time; arrivals during the wait are covered by it.
    void Retry(string accountId, TimeSpan delay)
    {
        lock (gate)
        {
            if (!waiting.Add(accountId)) return;
        }
        later(delay, () =>
        {
            lock (gate) waiting.Remove(accountId);
            _ = Start(accountId);
        });
    }
}
