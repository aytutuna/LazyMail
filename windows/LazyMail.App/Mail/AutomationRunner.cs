using Microsoft.UI.Dispatching;
using uniffi.lazymail_core;

namespace LazyMail;

// Starts the automation pass after each synced folder and every five minutes, and once at launch.
sealed class AutomationRunner
{
    static readonly TimeSpan Interval = TimeSpan.FromMinutes(5);

    readonly DispatcherQueueTimer ticker;
    readonly DispatcherQueue queue;

    public AutomationScheduler Scheduler { get; }

    public AutomationRunner(CoreHost host, DispatcherQueue queue)
    {
        this.queue = queue;
        Scheduler = new AutomationScheduler(
            id => host.Write(id, core => core.AutomationPass(id)),
            async () => (await host.Read(core => core.Accounts())).Select(a => a.Id).ToList(),
            Later);
        host.Event += e =>
        {
            if (e is CoreEvent.FolderSynced synced) _ = Scheduler.MailArrived(synced.AccountId);
        };
        ticker = queue.CreateTimer();
        ticker.Interval = Interval;
        ticker.Tick += (_, _) => _ = Scheduler.Tick();
        ticker.Start();
        _ = Scheduler.Tick();
    }

    // Nothing else holds a timer that is waiting, and one that is collected never fires.
    readonly HashSet<DispatcherQueueTimer> waiting = [];

    void Later(TimeSpan delay, Action action)
    {
        var timer = queue.CreateTimer();
        timer.Interval = delay;
        timer.IsRepeating = false;
        lock (waiting) waiting.Add(timer);
        timer.Tick += (_, _) =>
        {
            lock (waiting) waiting.Remove(timer);
            action();
        };
        timer.Start();
    }
}
