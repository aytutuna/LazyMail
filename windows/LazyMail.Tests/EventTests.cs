using System.Collections.Concurrent;
using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class EventTests
{
    // A stand-in for the UI thread: one thread that runs what is posted to it.
    sealed class FakeUiThread : IDisposable
    {
        readonly BlockingCollection<Action> queue = [];
        readonly Thread thread;

        public int ThreadId => thread.ManagedThreadId;

        public FakeUiThread()
        {
            thread = new Thread(() =>
            {
                foreach (var work in queue.GetConsumingEnumerable()) work();
            });
            thread.Start();
        }

        public void Post(Action work) => queue.Add(work);

        public void Dispose()
        {
            queue.CompleteAdding();
            thread.Join();
        }
    }

    [Fact]
    public void DeliversOnTheUiThreadInOrder()
    {
        using var ui = new FakeUiThread();
        var seen = new List<(string Account, int Thread)>();
        var done = new CountdownEvent(3);
        var relay = new EventRelay(ui.Post, e =>
        {
            seen.Add((((CoreEvent.NeedsSignIn)e).AccountId, Environment.CurrentManagedThreadId));
            done.Signal();
        });

        var core = new Thread(() =>
        {
            foreach (var id in new[] { "a", "b", "c" }) relay.OnEvent(new CoreEvent.NeedsSignIn(id, "r"));
        });
        core.Start();
        core.Join();

        Assert.True(done.Wait(TimeSpan.FromSeconds(5)));
        Assert.Equal(["a", "b", "c"], seen.Select(s => s.Account));
        Assert.All(seen, s => Assert.Equal(ui.ThreadId, s.Thread));
    }

    [Fact]
    public void StateFollowsTheEvents()
    {
        var state = new CoreState();
        state.Apply(new CoreEvent.NeedsSignIn("a", "password changed"));
        state.Apply(new CoreEvent.AiSignedOut());
        state.Apply(new CoreEvent.LeaseChanged(true));
        Assert.Equal("password changed", state.NeedsSignIn["a"]);
        Assert.True(state.AiSignedOut);
        Assert.True(state.LeaseHeld);

        state.SignedIn("a");
        state.Apply(new CoreEvent.LeaseChanged(false));
        Assert.Empty(state.NeedsSignIn);
        Assert.False(state.LeaseHeld);
    }

    static CoreEvent.RuleNotice Notice(int n) => new("a", "r", "Rule", n, "from", "subject " + n);

    [Fact]
    public void RuleNoticesKeepTheNewestTwentyAndClearOnDismiss()
    {
        var state = new CoreState();
        for (var n = 0; n < 25; n++) state.Apply(Notice(n));
        Assert.Equal(20, state.RuleNotices.Count);
        Assert.Equal(24, state.RuleNotices[0].MessageId);
        Assert.Equal(5, state.RuleNotices[^1].MessageId);

        state.ClearRuleNotices();
        Assert.Empty(state.RuleNotices);
        state.Apply(Notice(30));
        Assert.Single(state.RuleNotices);
    }

    [Fact]
    public async Task WritesOfOneAccountDoNotOverlap()
    {
        var queue = new AccountQueue();
        var running = 0;
        var most = 0;
        int Work()
        {
            var now = Interlocked.Increment(ref running);
            most = Math.Max(most, now);
            Thread.Sleep(20);
            Interlocked.Decrement(ref running);
            return now;
        }

        await Task.WhenAll(Enumerable.Range(0, 5).Select(_ => queue.Run("a", Work)));
        Assert.Equal(1, most);
    }

    [Fact]
    public async Task WritesOfDifferentAccountsRunTogether()
    {
        var queue = new AccountQueue();
        var both = new CountdownEvent(2);
        bool Work()
        {
            both.Signal();
            return both.Wait(TimeSpan.FromSeconds(5));
        }

        var results = await Task.WhenAll(queue.Run("a", Work), queue.Run("b", Work));
        Assert.All(results, Assert.True);
    }
}
