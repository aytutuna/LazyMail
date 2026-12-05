using uniffi.lazymail_core;

namespace LazyMail;

// The steps of section 23 that need the person's answers. Step 4, the Today page opening while
// the download runs, is the move from Account or Join to Backup.
public enum FirstRunStep
{
    Welcome,
    Ai,
    Account,
    Join,
    Backup,
    Tray,
    Crash,
    Organize,
    Done,
}

// Section 23 step 2. Only the first and the fourth hand mail to someone else, so only they need
// the account allowed to use a hosted or cloud engine.
public enum AiChoice
{
    Hosted,
    Local,
    Server,
    Cloud,
    Later,
}

// What starting the settings sync came to for the first account.
abstract record AccountOutcome
{
    public sealed record Created(string RecoveryCode) : AccountOutcome;

    public sealed record MustJoin : AccountOutcome;

    public sealed record Failed(string Detail) : AccountOutcome;

    // The account has no mailbox to keep settings in, so there is nothing to sync or back up.
    public sealed record NoSync : AccountOutcome;

    public static AccountOutcome Of(SettingsSetup? setup) => setup switch
    {
        SettingsSetup.Created c => new Created(c.RecoveryCode),
        SettingsSetup.MustJoin => new MustJoin(),
        SettingsSetup.Failed f => new Failed(f.Detail),
        _ => new NoSync(),
    };
}

// Where the person is in the first run. The window keeps one for the run of the app and the
// screens move it along; `save` is called after every move so a restart carries on from there.
sealed class FirstRunFlow
{
    readonly Action<FirstRunFlow> save;

    FirstRunFlow(FirstRunStep step, AiChoice ai, Action<FirstRunFlow> save)
    {
        Step = step;
        Ai = ai;
        this.save = save;
    }

    public FirstRunStep Step { get; private set; }

    // Hosted AI is the default of section 23; the choice is only recorded until an account exists.
    public AiChoice Ai { get; private set; }

    public string? AccountId { get; private set; }

    // Kept in memory for the Backup step; a restart makes a new one.
    public string? RecoveryCode { get; private set; }

    // Set while the Account step shows what went wrong with the settings sync.
    public string? FailedDetail { get; private set; }

    // Set instead of the detail when a restart finds the settings in a state that needs the person.
    public SettingsState? FailedState { get; private set; }

    public bool Active => Step != FirstRunStep.Done;

    // Steps 1 to 3 fill the page; from step 4 on the Today page shows the rest.
    public bool FillsPage => Step <= FirstRunStep.Join;

    // `step` and `ai` are what was saved last time. Mail accounts without a saved step belong to a
    // person who was never asked, so they are not asked now. `state` is what the core says about the
    // settings of `accountId`, the first account, if there is one.
    public static FirstRunFlow Open(string? step, string? ai, string? accountId, SettingsState state, Action<FirstRunFlow> save)
    {
        var choice = Enum.TryParse<AiChoice>(ai, out var parsed) ? parsed : AiChoice.Hosted;
        var hasAccounts = accountId is not null;
        if (!Enum.TryParse<FirstRunStep>(step, out var saved)) saved = hasAccounts ? FirstRunStep.Done : FirstRunStep.Welcome;
        if (saved == FirstRunStep.Done) return new FirstRunFlow(saved, choice, save);
        if (!hasAccounts && saved > FirstRunStep.Account) saved = FirstRunStep.Welcome;
        var flow = new FirstRunFlow(saved, choice, save) { AccountId = accountId };
        // An account made before the restart is not made again; what the settings sync came to is read again.
        if (hasAccounts && saved is FirstRunStep.Welcome or FirstRunStep.Ai or FirstRunStep.Account)
        {
            switch (state)
            {
                case SettingsState.NoKey:
                    flow.Step = FirstRunStep.Join;
                    break;
                case SettingsState.Ready:
                    flow.Step = FirstRunStep.Backup;
                    break;
                case SettingsState.NoSyncAccount:
                    flow.Step = FirstRunStep.Tray;
                    break;
                default:
                    flow.Step = FirstRunStep.Account;
                    flow.FailedState = state;
                    break;
            }
        }
        return flow;
    }

    public void Begin() => Move(FirstRunStep.Welcome, FirstRunStep.Ai);

    public void Choose(AiChoice choice)
    {
        if (Step != FirstRunStep.Ai) return;
        Ai = choice;
        Move(FirstRunStep.Ai, FirstRunStep.Account);
    }

    // The account exists now, whatever its settings sync came to.
    public void AccountAdded(string accountId, AccountOutcome outcome)
    {
        if (Step != FirstRunStep.Account) return;
        AccountId = accountId;
        Settle(outcome);
    }

    // Try again on a failed setup.
    public void SetupRetried(AccountOutcome outcome)
    {
        if (Step == FirstRunStep.Account && AccountId is not null) Settle(outcome);
    }

    void Settle(AccountOutcome outcome)
    {
        FailedDetail = null;
        FailedState = null;
        switch (outcome)
        {
            case AccountOutcome.Created created:
                RecoveryCode = created.RecoveryCode;
                To(FirstRunStep.Backup);
                break;
            case AccountOutcome.MustJoin:
                To(FirstRunStep.Join);
                break;
            case AccountOutcome.Failed failed:
                FailedDetail = failed.Detail;
                break;
            default:
                To(FirstRunStep.Tray);
                break;
        }
    }

    // The account works for mail without the settings sync; Devices shows what is missing.
    public void ContinueWithoutSync()
    {
        if (Step is FirstRunStep.Account or FirstRunStep.Join) To(FirstRunStep.Tray);
    }

    public void Joined(bool backupPossible)
    {
        if (Step == FirstRunStep.Join) To(backupPossible ? FirstRunStep.Backup : FirstRunStep.Tray);
    }

    // A new code made on the Backup step; it stays until the person says it is kept, like the one from setup.
    public void CodeMade(string code)
    {
        if (Step == FirstRunStep.Backup) RecoveryCode = code;
    }

    public void BackupDone()
    {
        RecoveryCode = null;
        Move(FirstRunStep.Backup, FirstRunStep.Tray);
    }

    public void TrayAnswered() => Move(FirstRunStep.Tray, FirstRunStep.Crash);

    // Organize needs an engine, so a person who chose Later is not offered it.
    public void CrashAnswered() => Move(FirstRunStep.Crash, Ai == AiChoice.Later ? FirstRunStep.Done : FirstRunStep.Organize);

    public void Finished() => Move(FirstRunStep.Organize, FirstRunStep.Done);

    // The calls that wait for an account: hosted and cloud engines may read mail only once the
    // person has chosen one of them and an account exists.
    public async Task ApplyAfterAccount(Func<string, bool, Task> allowCloud)
    {
        if (AccountId is null || Ai is not (AiChoice.Hosted or AiChoice.Cloud)) return;
        await allowCloud(AccountId, true);
    }

    // A restart during "Use this computer" drops the download, and the task engines are only pointed
    // at the built-in model once it is installed.
    public bool ModelInterrupted(bool installed, bool engineSet) => Active && Ai == AiChoice.Local && !(installed && engineSet);

    void Move(FirstRunStep from, FirstRunStep to)
    {
        if (Step == from) To(to);
    }

    void To(FirstRunStep step)
    {
        Step = step;
        save(this);
    }
}

// What section 23 step 5 offers: the code made with the settings, or a new one for the devices
// the person was shown.
sealed class BackupOffer(Func<Task<DeviceInfo[]>> list, Func<string[], Task<string>> reissue)
{
    // What the core says when the folder holds other devices than the ones it was given.
    const string DevicesChangedText = "not the ones that were shown";

    public Task<DeviceInfo[]> Devices() => list();

    // Devices with a record in the settings folder are the ones the core accepts as the keep list.
    public static string[] Keep(IEnumerable<DeviceInfo> shown) => shown.Where(d => d.HasRecord).Select(d => d.Id).ToArray();

    // Devices the new key would leave out because they have no record.
    public static int WouldLose(IEnumerable<DeviceInfo> shown) => shown.Count(d => !d.HasRecord);

    // The new code, or the devices as they are now when one joined or left since `shown` was read; the
    // person sees that list before anything is reissued.
    public async Task<(string? Code, DeviceInfo[]? Changed)> Reissue(DeviceInfo[] shown)
    {
        try
        {
            return (await reissue(Keep(shown)), null);
        }
        catch (CoreException.Sync e) when (e.detail.Contains(DevicesChangedText, StringComparison.Ordinal))
        {
            return (null, await list());
        }
    }
}

// What the core has said about each folder since this run of the app started. The first download is
// over once every folder the account lists has synced or failed; the core syncs them one after another,
// so a folder that has not started yet leaves the download unfinished.
sealed class DownloadWatch
{
    readonly HashSet<string> settled = [];

    // The newest line of progress, for the Organize step to show while it waits.
    public (uint Done, uint Total)? Latest { get; private set; }

    public bool Finished(IEnumerable<(string AccountId, string Folder)> folders)
    {
        var any = false;
        foreach (var (account, folder) in folders)
        {
            any = true;
            if (!settled.Contains(Key(account, folder))) return false;
        }
        return any;
    }

    public void Apply(CoreEvent e)
    {
        switch (e)
        {
            case CoreEvent.Progress p:
                Latest = (p.Done, p.Total);
                break;
            case CoreEvent.FolderSynced s:
                settled.Add(Key(s.AccountId, s.Folder));
                break;
            // A folder the server refuses is not waited for.
            case CoreEvent.FolderFailed f:
                settled.Add(Key(f.AccountId, f.Folder));
                break;
        }
    }

    static string Key(string account, string folder) => account + "\n" + folder;
}

enum ModelFetchState
{
    None,
    Running,
    Failed,
}

// The built-in model that "Use this computer" fetches in the first run. The task engines are pointed
// at the built-in one only after it is installed, so until then Today and the Organize step say what
// is going on instead of offering work that has no model to run on.
sealed class ModelFetch
{
    public ModelFetchState State { get; private set; }

    public string? Failure { get; private set; }

    // Raised on the UI thread after the state changed.
    public event Action? Changed;

    public void Start()
    {
        State = ModelFetchState.Running;
        Failure = null;
        Changed?.Invoke();
    }

    public void Done()
    {
        State = ModelFetchState.None;
        Failure = null;
        Changed?.Invoke();
    }

    public void Fail(string detail)
    {
        State = ModelFetchState.Failed;
        Failure = detail;
        Changed?.Invoke();
    }
}
