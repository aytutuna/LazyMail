namespace LazyMail.Tests;

public class UndoStackTests
{
    // Puts entries back into a list, a little slower than the caller's second key press.
    sealed class Reverts
    {
        public List<(string Account, long Entry)> Done { get; } = [];
        public TaskCompletionSource? Hold { get; set; }
        public long? FailOn { get; set; }
        public HashSet<long> Gone { get; } = [];

        public async Task<bool> Revert(string account, long entry)
        {
            if (Hold is { } hold) await hold.Task;
            if (FailOn == entry) throw new InvalidOperationException("failed");
            if (Gone.Contains(entry)) return false;
            Done.Add((account, entry));
            return true;
        }
    }

    [Fact]
    public async Task PutsBackTheLastActionNewestEntryFirst()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [7, 5, 6]);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 7L), ("a", 6L), ("a", 5L)], reverts.Done);
    }

    [Fact]
    public async Task AnOlderActionRecordedLateDoesNotReplaceTheNewerOne()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        var older = stack.Begin();
        var newer = stack.Begin();
        stack.Record(newer, "b", [9]);
        stack.Record(older, "a", [3]);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("b", 9L)], reverts.Done);
    }

    [Fact]
    public async Task ASecondUndoNeverReachesAnOlderAction()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1]);
        stack.Record(stack.Begin(), "a", [2]);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 2L)], reverts.Done);
    }

    [Fact]
    public async Task AnUndoPressedWhileOneRunsDoesNothing()
    {
        var stack = new UndoStack();
        var reverts = new Reverts { Hold = new TaskCompletionSource() };
        stack.Record(stack.Begin(), "a", [4]);
        var first = stack.Undo(reverts.Revert);
        Assert.Equal(UndoOutcome.Running, await stack.Undo(reverts.Revert));
        Assert.Equal(UndoOutcome.Running, await stack.Undo(reverts.Revert));
        reverts.Hold.SetResult();
        Assert.Equal(UndoOutcome.Done, await first);
        Assert.Equal([("a", 4L)], reverts.Done);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
    }

    [Fact]
    public async Task AnEntryThatFailsStaysForAnotherTry()
    {
        var stack = new UndoStack();
        var reverts = new Reverts { FailOn = 5 };
        stack.Record(stack.Begin(), "a", [5, 6]);
        await Assert.ThrowsAsync<InvalidOperationException>(() => stack.Undo(reverts.Revert));
        Assert.Equal([("a", 6L)], reverts.Done);
        reverts.FailOn = null;
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 6L), ("a", 5L)], reverts.Done);
    }

    [Fact]
    public async Task AnEntryReplacedByTheCoreIsTriedInItsPlace()
    {
        var stack = new UndoStack();
        var reverts = new Reverts { FailOn = 5 };
        stack.Record(stack.Begin(), "a", [5]);
        await Assert.ThrowsAsync<InvalidOperationException>(() => stack.Undo(reverts.Revert));
        stack.Replace("a", 5, 9);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 9L)], reverts.Done);
    }

    [Fact]
    public async Task AnActionThatCannotBeUndoneForgetsTheOneBefore()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1]);
        stack.Record(stack.Begin(), "a", []);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
        Assert.Empty(reverts.Done);
    }

    [Fact]
    public async Task AnActionThatDidNothingLeavesTheOneBeforeAlone()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1]);
        stack.Finish(stack.Begin(), "a", [], undoable: false, acted: 0);
        stack.Finish(stack.Begin(), "a", [], undoable: true, acted: 0);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 1L)], reverts.Done);
    }

    [Fact]
    public async Task ADeleteThatWroteSomethingForgetsTheOneBefore()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1]);
        stack.Finish(stack.Begin(), "a", [], undoable: false, acted: 2);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
    }

    [Fact]
    public async Task AnActionRecordedDuringAnUndoIsNotForgotten()
    {
        var stack = new UndoStack();
        var reverts = new Reverts { Hold = new TaskCompletionSource() };
        stack.Record(stack.Begin(), "a", [1]);
        var running = stack.Undo(reverts.Revert);
        stack.Record(stack.Begin(), "a", [2]);
        reverts.Hold.SetResult();
        await running;
        reverts.Hold = null;
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 1L), ("a", 2L)], reverts.Done);
    }

    [Fact]
    public async Task EntriesTheCoreNoLongerHasAreNotReportedAsUndone()
    {
        var stack = new UndoStack();
        var reverts = new Reverts { Gone = { 1, 2 } };
        stack.Record(stack.Begin(), "a", [1, 2]);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
        Assert.Empty(reverts.Done);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
    }

    [Fact]
    public async Task ForgettingEntriesKeepsTheRestOfTheAction()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1, 2, 3]);
        stack.Forget("a", [2, 3]);
        Assert.Equal(UndoOutcome.Done, await stack.Undo(reverts.Revert));
        Assert.Equal([("a", 1L)], reverts.Done);
    }

    [Fact]
    public async Task ForgettingEveryEntryOrOtherAccountsEntries()
    {
        var stack = new UndoStack();
        var reverts = new Reverts();
        stack.Record(stack.Begin(), "a", [1]);
        stack.Forget("b", [1]);
        stack.Forget("a", [1]);
        Assert.Equal(UndoOutcome.Nothing, await stack.Undo(reverts.Revert));
        Assert.Empty(reverts.Done);
    }
}
