namespace LazyMail.Tests;

public class PagerTests
{
    // A list of numbers served from memory a page at a time.
    sealed class Source(int total)
    {
        public List<int> Rows { get; } = Enumerable.Range(0, total).ToList();
        public List<(int Offset, int Limit)> Asked { get; } = [];
        public TaskCompletionSource? Hold { get; set; }

        public async Task<IReadOnlyList<int>> Fetch(int offset, int limit)
        {
            Asked.Add((offset, limit));
            var page = Rows.Skip(offset).Take(limit).ToList();
            if (Hold is { } hold) await hold.Task;
            return page;
        }
    }

    static Pager<int> Make(Source source, int page = 10) => new(page, source.Fetch, n => n);

    [Fact]
    public async Task ARowTakenOutButStillInTheSourceIsNotListedTwice()
    {
        var source = new Source(25);
        var pager = Make(source);
        await pager.Reset();
        pager.Remove(3);
        await pager.LoadMore();
        Assert.Equal(Enumerable.Range(0, 19).Where(n => n != 3), pager.Items);
        Assert.Equal(pager.Items.Distinct().Count(), pager.Items.Count);
    }

    [Fact]
    public async Task LoadsAPageAtATimeUntilTheEnd()
    {
        var source = new Source(25);
        var pager = Make(source);
        await pager.Reset();
        Assert.Equal(10, pager.Items.Count);
        Assert.True(pager.HasMore);
        await pager.LoadMore();
        await pager.LoadMore();
        Assert.Equal(25, pager.Items.Count);
        Assert.False(pager.HasMore);
        await pager.LoadMore();
        Assert.Equal([(0, 10), (10, 10), (20, 10)], source.Asked);
        Assert.Equal(Enumerable.Range(0, 25), pager.Items);
    }

    [Fact]
    public async Task AFullLastPageAsksOnceMoreAndStops()
    {
        var source = new Source(20);
        var pager = Make(source);
        await pager.Reset();
        await pager.LoadMore();
        Assert.True(pager.HasMore);
        await pager.LoadMore();
        Assert.False(pager.HasMore);
        Assert.Equal(20, pager.Items.Count);
    }

    [Fact]
    public async Task DoesNotAskTwiceWhileAPageIsComing()
    {
        var source = new Source(30) { Hold = new TaskCompletionSource() };
        var pager = Make(source);
        var first = pager.LoadMore();
        await pager.LoadMore();
        Assert.Single(source.Asked);
        source.Hold.SetResult();
        await first;
        Assert.Equal(10, pager.Items.Count);
    }

    [Fact]
    public async Task ADroppedPageDoesNotLandInTheNewList()
    {
        var source = new Source(30) { Hold = new TaskCompletionSource() };
        var pager = Make(source);
        var old = pager.LoadMore();
        var held = source.Hold;
        source.Hold = null;
        source.Rows.Clear();
        source.Rows.AddRange(Enumerable.Range(100, 5));
        await pager.Reset();
        Assert.Equal(Enumerable.Range(100, 5), pager.Items);
        held.SetResult();
        await old;
        Assert.Equal(Enumerable.Range(100, 5), pager.Items);
    }

    [Fact]
    public async Task ResetStartsOverFromTheTop()
    {
        var source = new Source(25);
        var pager = Make(source);
        await pager.Reset();
        await pager.LoadMore();
        await pager.Reset();
        Assert.Equal(10, pager.Items.Count);
        Assert.True(pager.HasMore);
    }

    [Fact]
    public async Task RefreshPutsNewRowsAtTheTopAndDropsGoneOnes()
    {
        var source = new Source(0);
        source.Rows.AddRange([50, 40, 30, 20, 10]);
        var pager = Make(source);
        await pager.Reset();
        source.Rows.Remove(30);
        source.Rows.InsertRange(0, [70, 60]);
        await pager.Refresh();
        Assert.Equal([70, 60, 50, 40, 20, 10], pager.Items);
    }

    [Fact]
    public async Task ARefreshDuringAPageLoadSaysItDidNothing()
    {
        var source = new Source(25);
        var pager = Make(source);
        await pager.Reset();
        source.Hold = new TaskCompletionSource();
        var load = pager.LoadMore();
        Assert.False(await pager.Refresh());
        source.Hold.SetResult();
        await load;
        source.Hold = null;
        Assert.True(await pager.Refresh());
    }

    [Fact]
    public async Task RefreshLeavesRowsBeyondTheLoadedPartAlone()
    {
        var source = new Source(25);
        var pager = Make(source);
        await pager.Reset();
        await pager.LoadMore();
        source.Rows.RemoveAt(0);
        await pager.Refresh();
        Assert.Equal(Enumerable.Range(1, 20), pager.Items);
        Assert.True(pager.HasMore);
    }

    [Fact]
    public async Task RefreshAfterAShortListFoundMoreWhenNewMailFillsIt()
    {
        var source = new Source(0);
        source.Rows.AddRange(Enumerable.Range(0, 5).Select(n => 100 - n));
        var pager = Make(source, 3);
        await pager.Reset();
        await pager.LoadMore();
        Assert.False(pager.HasMore);
        source.Rows.InsertRange(0, Enumerable.Range(0, 8).Select(n => 200 - n));
        await pager.Refresh();
        Assert.True(pager.HasMore);
        while (pager.HasMore) await pager.LoadMore();
        Assert.Equal(source.Rows, pager.Items);
    }

    [Fact]
    public async Task RefreshOfAListLongerThanTheLimitLeavesNoGap()
    {
        var source = new Source(0);
        source.Rows.AddRange(Enumerable.Range(0, 600).Select(n => 1000 - n));
        var pager = Make(source, 50);
        await pager.Reset();
        for (var i = 0; i < 10; i++) await pager.LoadMore();
        Assert.Equal(550, pager.Items.Count);
        source.Rows.InsertRange(0, Enumerable.Range(0, 8).Select(n => 2000 - n));
        await pager.Refresh();
        Assert.True(pager.HasMore);
        while (pager.HasMore) await pager.LoadMore();
        Assert.Equal(source.Rows, pager.Items);
    }

    [Fact]
    public async Task RefreshKeepsTheItemObjectsOfRowsThatDidNotChange()
    {
        var rows = new List<string> { "a", "b", "c" };
        var pager = new Pager<string>(10, (o, l) => Task.FromResult<IReadOnlyList<string>>(rows.Skip(o).Take(l).ToList()), s => s[0]);
        await pager.Reset();
        var moves = 0;
        pager.Items.CollectionChanged += (_, _) => moves++;
        await pager.Refresh();
        Assert.Equal(0, moves);
    }

    [Fact]
    public async Task RefreshReplacesARowThatChangedInPlace()
    {
        var rows = new List<string> { "a1", "b1", "c1" };
        var pager = new Pager<string>(10, (o, l) => Task.FromResult<IReadOnlyList<string>>(rows.Skip(o).Take(l).ToList()), s => s[0]);
        await pager.Reset();
        rows[1] = "b2";
        await pager.Refresh();
        Assert.Equal(["a1", "b2", "c1"], pager.Items);
    }

    [Fact]
    public async Task RefreshFollowsARowThatMovedUp()
    {
        var source = new Source(0);
        source.Rows.AddRange([3, 2, 1]);
        var pager = Make(source);
        await pager.Reset();
        source.Rows.Clear();
        source.Rows.AddRange([1, 3, 2]);
        await pager.Refresh();
        Assert.Equal([1, 3, 2], pager.Items);
    }

    [Fact]
    public async Task RemoveGivesTheNextRowToSelect()
    {
        var source = new Source(5);
        var pager = Make(source);
        await pager.Reset();
        Assert.Equal(3, pager.Remove(2));
        Assert.Equal([0, 1, 3, 4], pager.Items);
        Assert.Equal(3, pager.Remove(4));
        Assert.Equal([0, 1, 3], pager.Items);
    }

    [Fact]
    public async Task RemoveOfTheLastRowGivesTheOneBefore()
    {
        var source = new Source(3);
        var pager = Make(source);
        await pager.Reset();
        Assert.Equal(1, pager.Remove(2));
        Assert.Equal(0, pager.Remove(1));
        Assert.Equal(0, pager.Remove(0));
        Assert.Empty(pager.Items);
    }

    [Fact]
    public async Task RemoveFindsARowByItsKeyAfterItChanged()
    {
        var rows = new List<string> { "a1", "b1", "c1" };
        var pager = new Pager<string>(10, (o, l) => Task.FromResult<IReadOnlyList<string>>(rows.Skip(o).Take(l).ToList()), s => s[0]);
        await pager.Reset();
        rows[1] = "b2";
        await pager.Refresh();
        // The caller still holds the old object of the row.
        Assert.Equal("c1", pager.Remove("b1"));
        Assert.Equal(["a1", "c1"], pager.Items);
    }

    [Fact]
    public async Task RemoveOfARowThatIsNotThereChangesNothing()
    {
        var source = new Source(3);
        var pager = Make(source);
        await pager.Reset();
        Assert.Equal(0, pager.Remove(9));
        Assert.Equal(3, pager.Items.Count);
    }
}
