using System.Collections.Concurrent;

namespace LazyMail;

// Runs the writes of one account one after another and different accounts side by side.
sealed class AccountQueue
{
    readonly ConcurrentDictionary<string, SemaphoreSlim> locks = new();

    public async Task<T> Run<T>(string accountId, Func<T> work)
    {
        var gate = locks.GetOrAdd(accountId, _ => new SemaphoreSlim(1, 1));
        await gate.WaitAsync();
        try
        {
            return await Task.Run(work);
        }
        finally
        {
            gate.Release();
        }
    }
}
