namespace LazyMail;

enum UndoOutcome
{
    Done,
    Nothing,
    Running,
}

// The Undo entries the last action wrote, put back one at a time. Pressing Undo again while one
// is running, or after it, never reaches the actions before the last one.
sealed class UndoStack
{
    sealed class Batch(string accountId, List<long> entries)
    {
        public string AccountId { get; } = accountId;
        public List<long> Entries { get; } = entries;
    }

    Batch? last;
    int running;

    // What the latest action wrote; an action that cannot be undone records none, which forgets the one before.
    public void Record(string accountId, IEnumerable<long> entries)
    {
        var list = entries.OrderBy(id => id).ToList();
        last = list.Count > 0 ? new Batch(accountId, list) : null;
    }

    // Puts the newest entry back first. An entry that fails stays, with the ones before it, for another try.
    public async Task<UndoOutcome> Undo(Func<string, long, Task> revert)
    {
        if (Interlocked.Exchange(ref running, 1) == 1) return UndoOutcome.Running;
        try
        {
            if (last is not { } batch) return UndoOutcome.Nothing;
            while (batch.Entries.Count > 0)
            {
                await revert(batch.AccountId, batch.Entries[^1]);
                batch.Entries.RemoveAt(batch.Entries.Count - 1);
            }
            if (ReferenceEquals(last, batch)) last = null;
            return UndoOutcome.Done;
        }
        finally
        {
            Volatile.Write(ref running, 0);
        }
    }
}
