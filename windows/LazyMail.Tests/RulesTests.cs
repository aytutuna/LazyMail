using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class RulesTests
{
    static RuleInfo Rule(RuleConditions conditions, params RuleAction[] actions) =>
        new("r1", "Receipts", true, false, conditions, actions);

    static RuleConditions Conditions(string[]? from = null, bool? attachment = null, string? account = null) =>
        new(from ?? [], [], [], [], attachment, account);

    [Fact]
    public void Entries_split_on_commas_and_lines_and_drop_blanks()
    {
        Assert.Equal(["a@x.test", "b y", "c"], RuleDraft.Split(" a@x.test, b y ,,\r\nc\n"));
        Assert.Empty(RuleDraft.Split(" , \n"));
    }

    [Fact]
    public void A_rule_for_an_account_this_device_lacks_keeps_it_in_the_form()
    {
        var mine = new List<string> { "me@x.test" };
        Assert.Equal(2, RuleDraft.AccountChoices(mine, "other@y.test"));
        Assert.Equal(["me@x.test", "other@y.test"], mine);

        var same = new List<string> { "Me@X.test" };
        Assert.Equal(1, RuleDraft.AccountChoices(same, "me@x.test"));
        Assert.Single(same);

        Assert.Equal(0, RuleDraft.AccountChoices(new List<string> { "me@x.test" }, null));
    }

    [Fact]
    public void A_rule_comes_back_from_its_form_as_it_went_in()
    {
        var rule = new RuleInfo(
            "r1", "Receipts", false, false,
            new RuleConditions(["shop.test", "bank.test"], ["me@x.test"], ["receipt"], ["order number"], true, "me@x.test"),
            [new RuleAction.Label("Receipts"), new RuleAction.Move("Receipts"), new RuleAction.Flag(), new RuleAction.MarkRead(), new RuleAction.Notify(), new RuleAction.ForwardDraft("book@x.test")]);
        var back = RuleDraft.Of(rule)!.ToRule();
        // Records compare their arrays by reference, so the lists are compared by hand.
        Assert.Equal((rule.Id, rule.Name, rule.Enabled, rule.OnServer), (back.Id, back.Name, back.Enabled, back.OnServer));
        Assert.Equal(rule.Conditions.From, back.Conditions.From);
        Assert.Equal(rule.Conditions.To, back.Conditions.To);
        Assert.Equal(rule.Conditions.Subject, back.Conditions.Subject);
        Assert.Equal(rule.Conditions.Words, back.Conditions.Words);
        Assert.Equal((rule.Conditions.Attachment, rule.Conditions.AccountAddress), (back.Conditions.Attachment, back.Conditions.AccountAddress));
        Assert.Equal(rule.Actions, back.Actions);
    }

    [Fact]
    public void A_rule_with_two_actions_of_one_kind_is_not_offered_for_editing()
    {
        var rule = Rule(Conditions(["a"]), new RuleAction.Label("One"), new RuleAction.Label("Two"));
        Assert.Null(RuleDraft.Of(rule));
    }

    [Fact]
    public void A_rule_with_its_actions_in_another_order_is_not_offered_for_editing()
    {
        var rule = Rule(Conditions(["a"]), new RuleAction.Flag(), new RuleAction.Label("One"));
        Assert.Null(RuleDraft.Of(rule));
    }

    [Fact]
    public void A_rule_with_a_comma_in_a_condition_is_not_offered_for_editing()
    {
        var rule = Rule(Conditions(["Invoice, March"]), new RuleAction.Flag());
        Assert.Null(RuleDraft.Of(rule));
    }

    [Fact]
    public void A_sender_archive_is_one_line_with_its_count()
    {
        var own = new[] { new ActionUndoRow(31, ActionKind.ArchiveSender, 9, 300, 400, 900) };
        var item = Assert.Single(UndoList.Merge(own, [], []));
        Assert.Equal(("UndoOwnArchiveSender", 300u, 0L), (item.Key, item.Moves, item.MessageId));
    }

    [Fact]
    public void A_new_rule_says_what_is_missing_in_order()
    {
        var draft = new RuleDraft();
        Assert.Equal("RuleProblemName", draft.Problem());
        draft.Name = "Newsletters";
        Assert.Equal("RuleProblemCondition", draft.Problem());
        draft.Subject = " , ";
        Assert.Equal("RuleProblemCondition", draft.Problem());
        draft.Subject = "unsubscribe";
        Assert.Equal("RuleProblemAction", draft.Problem());
        draft.Label = true;
        Assert.Equal("RuleProblemLabel", draft.Problem());
        draft.LabelName = "News";
        draft.Move = true;
        Assert.Equal("RuleProblemFolder", draft.Problem());
        draft.Folder = "News";
        draft.Forward = true;
        Assert.Equal("RuleProblemForward", draft.Problem());
        draft.ForwardTo = "me@x.test";
        Assert.Null(draft.Problem());
    }

    [Fact]
    public void An_attachment_choice_alone_is_a_condition()
    {
        var draft = new RuleDraft { Name = "Files", Attachment = AttachmentChoice.Without, Flag = true };
        Assert.Null(draft.Problem());
        Assert.Equal(false, draft.ToRule().Conditions.Attachment);
    }

    [Fact]
    public void A_new_rule_has_no_id_and_runs_on_this_computer()
    {
        var rule = new RuleDraft { Name = " Mine ", From = "a", MarkRead = true }.ToRule();
        Assert.Equal("", rule.Id);
        Assert.Equal("Mine", rule.Name);
        Assert.False(rule.OnServer);
        Assert.True(rule.Enabled);
        Assert.Null(rule.Conditions.AccountAddress);
    }

    [Fact]
    public void A_rule_is_described_from_the_strings_it_is_given()
    {
        var rule = Rule(
            new RuleConditions(["shop.test"], [], ["receipt"], [], false, "me@x.test"),
            new RuleAction.Label("Receipts"), new RuleAction.Flag());
        var (when, then) = RuleDraft.Describe(rule, key => key switch
        {
            "RuleWhenFrom" => "from {0}",
            "RuleWhenSubject" => "subject {0}",
            "RuleWhenWithoutAttachment" => "no attachment",
            "RuleWhenAccount" => "for {0}",
            "RuleThenLabel" => "label {0}",
            "RuleThenFlag" => "flag",
            _ => key,
        });
        Assert.Equal("from shop.test; subject receipt; no attachment; for me@x.test", when);
        Assert.Equal("label Receipts; flag", then);
    }

    [Fact]
    public void The_undo_page_merges_the_three_lists_newest_first()
    {
        var own = new[]
        {
            new ActionUndoRow(11, ActionKind.Archive, 5, 1, 300, 900),
            new ActionUndoRow(12, ActionKind.LabelRemove, 6, 1, 100, 900),
        };
        var organizer = new[] { new UndoRun(7, 12, 3, 200) };
        var rules = new[] { new RuleUndoRow(21, "rule-flags", 8, 400, 900), new RuleUndoRow(22, "undo-imap-move", 0, 50, 900) };
        var items = UndoList.Merge(own, organizer, rules);
        Assert.Equal([400L, 300L, 200L, 100L, 50L], items.Select(i => i.Created));
        Assert.Equal(
            [UndoSource.Rule, UndoSource.Own, UndoSource.Organizer, UndoSource.Own, UndoSource.Rule],
            items.Select(i => i.Source));
        Assert.Equal(["UndoRuleFlags", "UndoOwnArchive", "UndoOrganizerRun", "UndoOwnLabelRemove", "UndoRuleMove"], items.Select(i => i.Key));
        var run = items.Single(i => i.Source == UndoSource.Organizer);
        Assert.Equal((7L, 12u, 3u), (run.Id, run.Moves, run.Labels));
        Assert.Equal(5, items.Single(i => i.Key == "UndoOwnArchive").MessageId);
        Assert.Equal(8, items.Single(i => i.Key == "UndoRuleFlags").MessageId);
    }

    [Fact]
    public void Every_kind_of_own_action_and_rule_row_has_its_own_text()
    {
        var own = Enum.GetValues<ActionKind>().Select(UndoList.OwnKey).ToList();
        Assert.Equal(own.Count, own.Distinct().Count());
        Assert.Equal("UndoRuleLabel", UndoList.RuleKey("rule-label"));
        Assert.Equal("UndoRuleDraft", UndoList.RuleKey("rule-draft"));
        Assert.Equal("UndoRuleMove", UndoList.RuleKey("gmail-move"));
    }

    [Fact]
    public void Rule_ids_are_shown_by_name_and_an_unknown_id_as_it_is()
    {
        RuleInfo[] rules = [Rule(Conditions(["a"]), new RuleAction.Flag()), Rule(Conditions(["b"]), new RuleAction.Flag()) with { Id = "r2", Name = "Bills" }];
        Assert.Equal(["Receipts", "Bills", "gone"], RuleDraft.Names(rules, ["r1", "r2", "gone"]));
    }
}
