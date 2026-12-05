using uniffi.lazymail_core;

namespace LazyMail;

enum AttachmentChoice
{
    Any,
    With,
    Without,
}

// What the rule form holds, and the rule it makes. A rule can carry several actions of one kind,
// which the form cannot show; From returns null for such a rule so it is never rewritten by it.
sealed class RuleDraft
{
    public string Id { get; set; } = "";
    public string Name { get; set; } = "";
    public bool Enabled { get; set; } = true;
    public string From { get; set; } = "";
    public string To { get; set; } = "";
    public string Subject { get; set; } = "";
    public string Words { get; set; } = "";
    public AttachmentChoice Attachment { get; set; }

    // The address of the one account the rule is for; null for every account.
    public string? Account { get; set; }
    public bool Label { get; set; }
    public string LabelName { get; set; } = "";
    public bool Move { get; set; }
    public string Folder { get; set; } = "";
    public bool Flag { get; set; }
    public bool MarkRead { get; set; }
    public bool Notify { get; set; }
    public bool Forward { get; set; }
    public string ForwardTo { get; set; } = "";

    // The addresses the account box offers, after "every account". A rule for an account this
    // device does not have gets its own entry, so saving the form keeps it. Returns the index to select.
    public static int AccountChoices(List<string> addresses, string? rule)
    {
        if (rule is null) return 0;
        var at = addresses.FindIndex(a => string.Equals(a, rule, StringComparison.OrdinalIgnoreCase));
        if (at < 0)
        {
            addresses.Add(rule);
            at = addresses.Count - 1;
        }
        return at + 1;
    }

    // Entries are separated by commas or new lines.
    public static string[] Split(string text) =>
        text.Split([',', '\n', '\r'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    // Rule ids as the people know them; an id with no rule here shows as it is.
    public static string[] Names(IEnumerable<RuleInfo> rules, IEnumerable<string> ids) =>
        ids.Select(id => rules.FirstOrDefault(r => r.Id == id)?.Name ?? id).ToArray();

    static string Join(string[] entries) => string.Join(", ", entries);

    public static RuleDraft? Of(RuleInfo rule)
    {
        var kinds = rule.Actions.Select(a => a.GetType()).ToList();
        if (kinds.Distinct().Count() != kinds.Count) return null;
        // The form writes actions in its own order, so a rule in another order would change on save.
        var order = rule.Actions.Select(a => a switch
        {
            RuleAction.Label => 0,
            RuleAction.Move => 1,
            RuleAction.Flag => 2,
            RuleAction.MarkRead => 3,
            RuleAction.Notify => 4,
            _ => 5,
        }).ToList();
        if (order.Zip(order.Skip(1), (a, b) => a > b).Any(x => x)) return null;
        // The form holds each list as text cut at commas, so an entry with one could not come back whole.
        var lists = new[] { rule.Conditions.From, rule.Conditions.To, rule.Conditions.Subject, rule.Conditions.Words };
        if (lists.SelectMany(l => l).Any(e => e.AsSpan().IndexOfAny(",\r\n") >= 0)) return null;
        var draft = new RuleDraft
        {
            Id = rule.Id,
            Name = rule.Name,
            Enabled = rule.Enabled,
            From = Join(rule.Conditions.From),
            To = Join(rule.Conditions.To),
            Subject = Join(rule.Conditions.Subject),
            Words = Join(rule.Conditions.Words),
            Attachment = rule.Conditions.Attachment switch
            {
                true => AttachmentChoice.With,
                false => AttachmentChoice.Without,
                null => AttachmentChoice.Any,
            },
            Account = rule.Conditions.AccountAddress,
        };
        foreach (var action in rule.Actions)
        {
            switch (action)
            {
                case RuleAction.Label l:
                    draft.Label = true;
                    draft.LabelName = l.Name;
                    break;
                case RuleAction.Move m:
                    draft.Move = true;
                    draft.Folder = m.Folder;
                    break;
                case RuleAction.Flag:
                    draft.Flag = true;
                    break;
                case RuleAction.MarkRead:
                    draft.MarkRead = true;
                    break;
                case RuleAction.Notify:
                    draft.Notify = true;
                    break;
                case RuleAction.ForwardDraft f:
                    draft.Forward = true;
                    draft.ForwardTo = f.To;
                    break;
            }
        }
        return draft;
    }

    bool HasCondition => Split(From).Length + Split(To).Length + Split(Subject).Length + Split(Words).Length > 0
        || Attachment != AttachmentChoice.Any;

    // The .resw key of what the person still has to fill in, or null when the rule can be saved.
    // The core checks the rest (lengths, the address).
    public string? Problem()
    {
        if (Name.Trim() == "") return "RuleProblemName";
        if (!HasCondition) return "RuleProblemCondition";
        if (!(Label || Move || Flag || MarkRead || Notify || Forward)) return "RuleProblemAction";
        if (Label && LabelName.Trim() == "") return "RuleProblemLabel";
        if (Move && Folder.Trim() == "") return "RuleProblemFolder";
        if (Forward && ForwardTo.Trim() == "") return "RuleProblemForward";
        return null;
    }

    public RuleInfo ToRule()
    {
        var actions = new List<RuleAction>();
        if (Label) actions.Add(new RuleAction.Label(LabelName.Trim()));
        if (Move) actions.Add(new RuleAction.Move(Folder.Trim()));
        if (Flag) actions.Add(new RuleAction.Flag());
        if (MarkRead) actions.Add(new RuleAction.MarkRead());
        if (Notify) actions.Add(new RuleAction.Notify());
        if (Forward) actions.Add(new RuleAction.ForwardDraft(ForwardTo.Trim()));
        return new RuleInfo(
            Id,
            Name.Trim(),
            Enabled,
            false,
            new RuleConditions(
                Split(From),
                Split(To),
                Split(Subject),
                Split(Words),
                Attachment switch
                {
                    AttachmentChoice.With => true,
                    AttachmentChoice.Without => false,
                    _ => null,
                },
                Account),
            [.. actions]);
    }

    // One line that says what the rule looks for and one what it does, from the strings named by
    // the lookup (each a format with one argument, except the plain ones).
    public static (string When, string Then) Describe(RuleInfo rule, Func<string, string> text)
    {
        var c = rule.Conditions;
        var when = new List<string>();
        if (c.From.Length > 0) when.Add(string.Format(text("RuleWhenFrom"), Join(c.From)));
        if (c.To.Length > 0) when.Add(string.Format(text("RuleWhenTo"), Join(c.To)));
        if (c.Subject.Length > 0) when.Add(string.Format(text("RuleWhenSubject"), Join(c.Subject)));
        if (c.Words.Length > 0) when.Add(string.Format(text("RuleWhenWords"), Join(c.Words)));
        if (c.Attachment is { } with) when.Add(text(with ? "RuleWhenWithAttachment" : "RuleWhenWithoutAttachment"));
        if (c.AccountAddress is { } account) when.Add(string.Format(text("RuleWhenAccount"), account));
        var then = rule.Actions.Select(a => a switch
        {
            RuleAction.Label l => string.Format(text("RuleThenLabel"), l.Name),
            RuleAction.Move m => string.Format(text("RuleThenMove"), m.Folder),
            RuleAction.Flag => text("RuleThenFlag"),
            RuleAction.MarkRead => text("RuleThenMarkRead"),
            RuleAction.Notify => text("RuleThenNotify"),
            RuleAction.ForwardDraft f => string.Format(text("RuleThenForward"), f.To),
            _ => "",
        });
        return (string.Join("; ", when), string.Join("; ", then.Where(t => t != "")));
    }
}
