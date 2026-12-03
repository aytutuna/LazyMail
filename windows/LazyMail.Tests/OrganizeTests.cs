using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class OrganizeTests
{
    static OrganizeFolderPlan Folder(string name, uint messages, uint inPlace, bool moves = true) =>
        new(name, null, 1, messages, inPlace, moves);

    static OrganizePlan Plan(params OrganizeFolderPlan[] folders) => new(folders, 0, 0, 0, 7);

    static AutomationReport Stopped(AutomationStop stop) => new(stop, null, null);

    [Fact]
    public void Hosted_is_explained_once_and_own_cloud_every_time()
    {
        Assert.Equal(NoticeStep.Go, EngineNotice.Needed(AiEngineClass.Local, false));
        Assert.Equal(NoticeStep.Ask, EngineNotice.Needed(AiEngineClass.Hosted, false));
        Assert.Equal(NoticeStep.Go, EngineNotice.Needed(AiEngineClass.Hosted, true));
        Assert.Equal(NoticeStep.Ask, EngineNotice.Needed(AiEngineClass.Cloud, true));
    }

    [Fact]
    public void Accepting_an_own_cloud_key_does_not_count_as_seeing_the_hosted_notice()
    {
        // A person accepts the cloud cost, then switches Organize to hosted AI.
        Assert.Null(EngineNotice.SeenKey(AiEngineClass.Cloud, "me@demo.test"));
        Assert.Null(EngineNotice.SeenKey(AiEngineClass.Local, "me@demo.test"));
        var key = EngineNotice.SeenKey(AiEngineClass.Hosted, "Me@Demo.test");
        Assert.Equal("organize.notice.hosted.me@demo.test", key);
        var file = Path.Combine(Path.GetTempPath(), Guid.NewGuid() + ".json");
        try
        {
            var settings = new LocalSettings(file);
            Assert.Equal(NoticeStep.Ask, EngineNotice.Needed(AiEngineClass.Hosted, settings.Get(key!, false)));
            settings.Set(key!, true);
            Assert.Equal(NoticeStep.Go, EngineNotice.Needed(AiEngineClass.Hosted, settings.Get(key!, false)));
            Assert.False(settings.Get(EngineNotice.SeenKey(AiEngineClass.Hosted, "other@demo.test")!, false));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void Cost_is_rounded_up_and_unknown_stays_unknown()
    {
        Assert.Null(EngineNotice.Cost(null));
        Assert.Equal("$0.01", EngineNotice.Cost(0.0012));
        Assert.Equal("$1.25", EngineNotice.Cost(1.241));
    }

    [Fact]
    public void Only_the_refusal_for_an_account_not_allowed_asks_for_consent()
    {
        Assert.True(EngineNotice.AccountNotAllowed(new CoreException.Ai("nothing_allowed", "x")));
        Assert.False(EngineNotice.AccountNotAllowed(new CoreException.Ai("signed_out", "x")));
        Assert.False(EngineNotice.AccountNotAllowed(new CoreException.Busy("x")));
    }

    [Fact]
    public void Core_refusals_the_person_can_act_on_get_their_own_text()
    {
        Assert.Equal("ProblemNothingAllowed", EngineNotice.ProblemKey(new CoreException.Ai("nothing_allowed", "x")));
        Assert.Equal("ProblemSignedOut", EngineNotice.ProblemKey(new CoreException.Ai("signed_out", "x")));
        Assert.Null(EngineNotice.ProblemKey(new CoreException.Ai("schema_mismatch", "x")));
        Assert.Null(EngineNotice.ProblemKey(new InvalidOperationException()));
    }

    [Fact]
    public void Moves_wait_for_labels_and_a_change_to_the_plan_takes_them_back()
    {
        var flow = new OrganizeFlow();
        var plan = Plan(Folder("Bills", 10, 4), Folder("Unsure", 5, 0, moves: false));
        Assert.Equal(6u, OrganizeFlow.ToMove(plan));
        Assert.True(flow.CanLabel(plan));
        Assert.False(flow.CanMove(plan));
        flow.LabelsDone(7, 1);
        Assert.True(flow.CanMove(plan));
        flow.PlanChanged();
        Assert.False(flow.CanMove(plan));
        Assert.False(flow.CanMove(Plan(Folder("Bills", 4, 4))));
    }

    [Fact]
    public void Moves_go_only_through_the_plan_the_labels_were_put_on()
    {
        var flow = new OrganizeFlow();
        flow.LabelsDone(7, 1);
        // Mail arrives after Label: the refreshed plan is newer, the move still stops at 7.
        var newer = new OrganizePlan([Folder("Bills", 12, 4)], 0, 0, 0, 9);
        Assert.True(flow.CanMove(newer));
        Assert.Equal(7, flow.LabelledThrough);
        Assert.Equal(1u, flow.LabelledToMove);
        flow.PlanChanged();
        flow.LabelsDone(9, 1);
        Assert.Equal(9, flow.LabelledThrough);
    }

    [Fact]
    public void An_added_domain_is_what_stops_protecting_a_sender_it_covers()
    {
        string[] added = ["clinic.example", "dr@home.test"];
        Assert.Equal("clinic.example", OrganizeFlow.UnprotectEntry("Nurse@Mail.Clinic.example", ProtectedReason.Added, added));
        Assert.Equal("dr@home.test", OrganizeFlow.UnprotectEntry("dr@home.test", ProtectedReason.Added, added));
        Assert.Equal("service@chase.com", OrganizeFlow.UnprotectEntry("service@chase.com", ProtectedReason.Bank, added));
        Assert.Equal("x@other.test", OrganizeFlow.UnprotectEntry("x@other.test", ProtectedReason.Added, added));
    }

    [Fact]
    public void Undo_runs_join_the_moves_and_labels_of_one_run()
    {
        var runs = OrganizeFlow.UndoRuns([
            new OrganizeUndoBatch(1, OrganizeStage.Labels, 8, 100),
            new OrganizeUndoBatch(1, OrganizeStage.Moves, 5, 120),
            new OrganizeUndoBatch(2, OrganizeStage.Moves, 3, 200),
        ]);
        Assert.Equal([new UndoRun(2, 3, 0, 200), new UndoRun(1, 5, 8, 120)], runs);
    }

    [Fact]
    public async Task A_pass_runs_for_mail_that_arrived_and_is_reported()
    {
        var asked = new List<string>();
        var scheduler = new AutomationScheduler(
            id => { asked.Add(id); return Task.FromResult(new AutomationReport(null, null, new AutomationModel.Ran(2))); },
            () => Task.FromResult<IReadOnlyList<string>>(["a", "b"]),
            (_, _) => { });
        var reported = new List<string>();
        scheduler.Passed += (id, _) => reported.Add(id);
        await scheduler.MailArrived("a");
        await scheduler.Tick();
        Assert.Equal(["a", "a", "b"], asked);
        Assert.Equal(["a", "a", "b"], reported);
    }

    [Fact]
    public async Task Mail_during_a_pass_means_one_more_pass()
    {
        var gate = new TaskCompletionSource();
        var calls = 0;
        var scheduler = new AutomationScheduler(
            async _ =>
            {
                if (++calls == 1) await gate.Task;
                return new AutomationReport(null, null, null);
            },
            () => Task.FromResult<IReadOnlyList<string>>([]),
            (_, _) => { });
        var first = scheduler.MailArrived("a");
        await scheduler.MailArrived("a");
        await scheduler.MailArrived("a");
        gate.SetResult();
        await first;
        Assert.Equal(2, calls);
    }

    [Fact]
    public async Task A_debounced_pass_is_retried_once_after_the_wait()
    {
        var waits = new List<(TimeSpan, Action)>();
        var calls = 0;
        var scheduler = new AutomationScheduler(
            _ => Task.FromResult(++calls == 1 ? Stopped(new AutomationStop.Debounced(20)) : new AutomationReport(null, null, null)),
            () => Task.FromResult<IReadOnlyList<string>>([]),
            (d, a) => waits.Add((d, a)));
        await scheduler.MailArrived("a");
        await scheduler.MailArrived("a");
        Assert.Single(waits);
        Assert.Equal(TimeSpan.FromSeconds(21), waits[0].Item1);
        Assert.Equal(2, calls);
        waits[0].Item2();
        await Task.Delay(50);
        Assert.Equal(3, calls);
    }

    [Fact]
    public async Task Another_computer_being_main_is_not_retried_and_a_core_error_is_swallowed()
    {
        var waits = 0;
        var scheduler = new AutomationScheduler(
            id => id == "a"
                ? Task.FromResult(Stopped(new AutomationStop.NotMainComputer()))
                : throw new CoreException.SignIn("again"),
            () => Task.FromResult<IReadOnlyList<string>>([]),
            (_, _) => waits++);
        await scheduler.MailArrived("a");
        await scheduler.MailArrived("b");
        Assert.Equal(0, waits);
    }

    [Fact]
    public async Task A_pass_that_fails_for_another_reason_does_not_stop_later_passes()
    {
        var calls = 0;
        var scheduler = new AutomationScheduler(
            _ => ++calls == 1 ? throw new InvalidOperationException("core gone") : Task.FromResult(new AutomationReport(null, null, null)),
            () => Task.FromResult<IReadOnlyList<string>>([]),
            (_, _) => { });
        await scheduler.MailArrived("a");
        await scheduler.MailArrived("a");
        Assert.Equal(2, calls);
    }
}
