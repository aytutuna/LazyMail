using System.Collections.ObjectModel;

namespace LazyMail;

// A list that fills a page at a time as the person scrolls. A load that is overtaken by a reset
// is dropped, so rows of an earlier list never land in the new one.
sealed class Pager<T>(int pageSize, Func<int, int, Task<IReadOnlyList<T>>> fetch, Func<T, object> key)
{
    // The most rows a refresh asks for; a list scrolled further than this is cut back to it, and the rest loads again on scrolling.
    const int RefreshLimit = 500;

    int generation;
    bool loading;

    public ObservableCollection<T> Items { get; } = [];

    public bool HasMore { get; private set; } = true;

    public async Task Reset()
    {
        generation++;
        loading = false;
        Items.Clear();
        HasMore = true;
        await LoadMore();
    }

    public async Task LoadMore()
    {
        if (loading || !HasMore) return;
        loading = true;
        var mine = generation;
        try
        {
            var page = await fetch(Items.Count, pageSize);
            if (mine != generation) return;
            // A row taken out of the list while the core still holds it comes back at the next offset.
            var listed = Items.Select(key).ToHashSet();
            foreach (var item in page)
                if (listed.Add(key(item))) Items.Add(item);
            HasMore = page.Count >= pageSize;
        }
        finally
        {
            if (mine == generation) loading = false;
        }
    }

    // The top of the list as the core has it now, for Apply. Null when a page load was running.
    public async Task<Top?> FetchTop()
    {
        if (loading) return null;
        var mine = generation;
        var count = Math.Clamp(Items.Count, pageSize, RefreshLimit);
        return new Top(mine, count, await fetch(0, count));
    }

    // Brings the top of the list up to date without moving the rows the person is looking at:
    // rows that are gone are removed, new ones inserted where they belong, changed ones replaced.
    // False when a page load was running, so nothing was done and the caller tries again after it.
    public async Task<bool> Refresh()
    {
        var top = await FetchTop();
        return top is not null && Apply(top);
    }

    public bool Apply(Top top)
    {
        var (mine, count, fresh) = top;
        if (mine != generation || loading) return mine != generation;
        // New mail pushes rows past the fetched part, and rows kept beyond it would leave a gap.
        var cut = Items.Count > count;
        while (Items.Count > count) Items.RemoveAt(Items.Count - 1);
        var wanted = fresh.Select(key).ToHashSet();
        for (var i = Items.Count - 1; i >= 0; i--)
            if (!wanted.Contains(key(Items[i]))) Items.RemoveAt(i);
        for (var i = 0; i < fresh.Count; i++)
        {
            if (i < Items.Count && key(Items[i]).Equals(key(fresh[i])))
            {
                if (!Equals(Items[i], fresh[i])) Items[i] = fresh[i];
                continue;
            }
            var at = IndexOf(fresh[i], i + 1);
            if (at >= 0) Items.Move(at, i);
            else Items.Insert(Math.Min(i, Items.Count), fresh[i]);
        }
        HasMore = cut || fresh.Count >= count;
        return true;
    }

    public sealed record Top(int Generation, int Count, IReadOnlyList<T> Rows);

    int IndexOf(T item, int from)
    {
        for (var i = from; i < Items.Count; i++)
            if (key(Items[i]).Equals(key(item))) return i;
        return -1;
    }

    // Takes a row out and returns the one to select in its place: the next, or the one before
    // when it was the last.
    public T? Remove(T item)
    {
        var at = IndexOf(item, 0);
        if (at < 0) return default;
        Items.RemoveAt(at);
        if (Items.Count == 0) return default;
        return Items[Math.Min(at, Items.Count - 1)];
    }
}
