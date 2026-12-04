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
    int started;
    int recorded;

    // Numbers an action as it starts, so a slow one finishing late cannot replace a newer one's record.
    public int Begin() => Interlocked.Increment(ref started);

    // What the latest action wrote; an action that cannot be undone records none, which forgets the one before.
    public void Record(int number, string accountId, IEnumerable<long> entries)
    {
        if (number < recorded) return;
        recorded = number;
        var list = entries.OrderBy(id => id).ToList();
        last = list.Count > 0 ? new Batch(accountId, list) : null;
    }

    // Records what an action did once it is over. An action that wrote nothing, or never got to
    // change anything, leaves the earlier action's Undo as it was.
    public void Finish(int number, string accountId, IReadOnlyCollection<long> written, bool undoable, int acted)
    {
        if (written.Count > 0 || (!undoable && acted > 0)) Record(number, accountId, written);
    }

    // An entry whose revert failed left a new one for what is still to put back.
    public void Replace(string accountId, long old, long next)
    {
        if (last is { } batch && batch.AccountId == accountId)
        {
            var at = batch.Entries.IndexOf(old);
            if (at >= 0) batch.Entries[at] = next;
        }
    }

    // Entries whose mail is gone, as after the Trash was emptied; the rest of the last action stays.
    public void Forget(string accountId, IReadOnlyCollection<long> entries)
    {
        if (last is not { } batch || batch.AccountId != accountId) return;
        batch.Entries.RemoveAll(id => entries.Contains(id));
        if (batch.Entries.Count == 0) last = null;
    }

    // Puts the newest entry back first. An entry that fails stays, with the ones before it, for
    // another try. An entry the core no longer has (revert says false) is dropped; when none
    // could be put back, nothing was undone.
    public async Task<UndoOutcome> Undo(Func<string, long, Task<bool>> revert)
    {
        if (Interlocked.Exchange(ref running, 1) == 1) return UndoOutcome.Running;
        try
        {
            if (last is not { } batch) return UndoOutcome.Nothing;
            var restored = false;
            while (batch.Entries.Count > 0)
            {
                restored |= await revert(batch.AccountId, batch.Entries[^1]);
                batch.Entries.RemoveAt(batch.Entries.Count - 1);
            }
            if (ReferenceEquals(last, batch)) last = null;
            return restored ? UndoOutcome.Done : UndoOutcome.Nothing;
        }
        finally
        {
            Volatile.Write(ref running, 0);
        }
    }
}
