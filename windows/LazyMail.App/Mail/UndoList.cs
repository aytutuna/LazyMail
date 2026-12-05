using uniffi.lazymail_core;

namespace LazyMail;

enum UndoSource
{
    // Something the person did: a move, an archive, a trashing or a label edit.
    Own,
    // One run of the organizer, moves and labels together.
    Organizer,
    // What a rule did to one message (MessageId is 0 when the entry does not say which).
    Rule,
}

// One line of the Undo page. `Key` names the .resw text for it; `Id` is the entry of the core
// (or the organizer run) that puts it back.
sealed record UndoItem(UndoSource Source, long Id, string Key, long Created, long MessageId = 0, uint Moves = 0, uint Labels = 0);

// The three lists the core keeps, as one list for the page (section 10).
static class UndoList
{
    public static IReadOnlyList<UndoItem> Merge(
        IEnumerable<ActionUndoRow> own,
        IEnumerable<UndoRun> organizer,
        IEnumerable<RuleUndoRow> rules) =>
        own.Select(r => r.Action == ActionKind.ArchiveSender
            ? new UndoItem(UndoSource.Own, r.EntryId, OwnKey(r.Action), r.Created, Moves: r.Count)
            : new UndoItem(UndoSource.Own, r.EntryId, OwnKey(r.Action), r.Created, r.MessageId))
            .Concat(organizer.Select(r => new UndoItem(UndoSource.Organizer, r.Run, "UndoOrganizerRun", r.Created, Moves: r.Moves, Labels: r.Labels)))
            .Concat(rules.Select(r => new UndoItem(UndoSource.Rule, r.EntryId, RuleKey(r.Kind), r.Created, r.MessageId)))
            .OrderByDescending(i => i.Created)
            .ToList();

    public static string OwnKey(ActionKind kind) => kind switch
    {
        ActionKind.Move => "UndoOwnMove",
        ActionKind.Archive => "UndoOwnArchive",
        ActionKind.Trash => "UndoOwnTrash",
        ActionKind.ArchiveSender => "UndoOwnArchiveSender",
        ActionKind.LabelAdd => "UndoOwnLabelAdd",
        _ => "UndoOwnLabelRemove",
    };

    // The kinds are those of lazymail-rules: the flags, label and draft a rule changed, and the
    // moves it made on each kind of account.
    public static string RuleKey(string kind) => kind switch
    {
        "rule-flags" => "UndoRuleFlags",
        "rule-label" => "UndoRuleLabel",
        "rule-draft" => "UndoRuleDraft",
        _ => "UndoRuleMove",
    };
}
