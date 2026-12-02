using uniffi.lazymail_core;

namespace LazyMail;

// One run of the organizer as the Undo list shows it: the moves and the labels made together.
sealed record UndoRun(long Run, uint Moves, uint Labels, long Created);

// What the Organize page lets the person do next. Labels come before any move (section 14), so
// a change to the plan makes the labels out of date until they are put on again.
sealed class OrganizeFlow
{
    public bool LabelsApplied { get; private set; }

    // The plan the labels were put on; mail that arrived later has none and is not moved.
    public long LabelledThrough { get; private set; }

    // How many messages the labelled plan moves; the Move dialog counts these, not newer mail.
    public uint LabelledToMove { get; private set; }

    public void LabelsDone(long through, uint toMove)
    {
        LabelsApplied = true;
        LabelledThrough = through;
        LabelledToMove = toMove;
    }

    public void PlanChanged() => LabelsApplied = false;

    // Mail the plan would move: not already in its folder, and not left in Unsure.
    public static uint ToMove(OrganizePlan plan) =>
        (uint)plan.Folders.Where(f => f.Moves).Sum(f => (long)f.Messages - f.InPlace);

    public bool CanLabel(OrganizePlan plan) => ToMove(plan) > 0;

    public bool CanMove(OrganizePlan plan) => LabelsApplied && ToMove(plan) > 0;

    // What to take off the list for a sender: one the person added is covered by their own entry,
    // which can be a whole domain, and the core checks that list before any removal.
    public static string UnprotectEntry(string address, ProtectedReason reason, IEnumerable<string> added)
    {
        var address_ = address.Trim().ToLowerInvariant();
        if (reason != ProtectedReason.Added) return address_;
        var domain = address_[(address_.LastIndexOf('@') + 1)..];
        return added.FirstOrDefault(e => e.Contains('@')
            ? e == address_
            : domain == e || domain.EndsWith("." + e, StringComparison.Ordinal)) ?? address_;
    }

    public static IReadOnlyList<UndoRun> UndoRuns(IEnumerable<OrganizeUndoBatch> batches) =>
        batches
            .GroupBy(b => b.Run)
            .Select(g => new UndoRun(
                g.Key,
                (uint)g.Where(b => b.Stage == OrganizeStage.Moves).Sum(b => (long)b.Count),
                (uint)g.Where(b => b.Stage == OrganizeStage.Labels).Sum(b => (long)b.Count),
                g.Max(b => b.Created)))
            .OrderByDescending(r => r.Created)
            .ToList();
}
