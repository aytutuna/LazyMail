using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// What a first-run screen needs from the window: where the person is, whether the first download is
// over, and a call to make once a step has moved on so the screen can be replaced.
sealed record FirstRunContext(FirstRunFlow Flow, DownloadWatch Download, Action Moved);

// One step of section 23, drawn like a Settings section: the same buttons, notices and dialogs.
// The window replaces the section when the step changes.
sealed class FirstRunSection : SettingsSection
{
    // The promises of section 2 that the person decides on before the first account.
    static readonly string[] Promises = ["FirstRunPromiseAi", "FirstRunPromiseMail", "FirstRunPromiseUndo", "FirstRunPromiseLocal"];

    readonly FirstRunContext run;
    readonly FirstRunStep step;
    readonly NewAccount account;
    readonly BackupOffer backup;
    readonly Dictionary<AiChoice, UIElement> details = [];

    AiChoice picked;
    DeviceInfo[]? shown;
    bool devicesChanged;
    TextBlock? downloadLine;

    public FirstRunSection(SettingsContext ctx, FirstRunContext run) : base(ctx, TitleKey(run.Flow.Step))
    {
        this.run = run;
        step = run.Flow.Step;
        picked = run.Flow.Ai;
        account = new NewAccount(ctx.Host);
        backup = new BackupOffer(() => ctx.Host.Read(c => c.Devices()), keep => ctx.Host.Write(CoreHost.SettingsQueue, c => c.ReissueRecovery(keep)));
    }

    public static string TitleKey(FirstRunStep step) => "FirstRun" + step + "Title";

    protected override bool Wants(CoreEvent e) => step switch
    {
        FirstRunStep.Organize => e is CoreEvent.FolderSynced or CoreEvent.FolderFailed,
        _ => false,
    };

    protected override async Task Handle(CoreEvent e)
    {
        if (step == FirstRunStep.Organize && e is CoreEvent.Progress && downloadLine is not null)
        {
            downloadLine.Text = DownloadText();
            return;
        }
        if (step == FirstRunStep.Join && e is CoreEvent.SettingsChanged or CoreEvent.KeyReplaced or CoreEvent.LeaseChanged)
        {
            await Guard(Joined);
            return;
        }
        await base.Handle(e);
    }

    protected override async Task Fill(StackPanel into)
    {
        switch (step)
        {
            case FirstRunStep.Welcome:
                FillWelcome(into);
                break;
            case FirstRunStep.Ai:
                await FillAi(into);
                break;
            case FirstRunStep.Account:
                FillAccount(into);
                break;
            case FirstRunStep.Join:
                await FillJoin(into);
                break;
            case FirstRunStep.Backup:
                FillBackup(into);
                break;
            case FirstRunStep.Tray:
                YesNo(into, "FirstRunTrayBody", "FirstRunTrayYes", "FirstRunTrayNo", LocalKeys.Tray, true, run.Flow.TrayAnswered, on => App.Running!.UseTray(on));
                break;
            case FirstRunStep.Crash:
                YesNo(into, "FirstRunCrashBody", "FirstRunCrashYes", "FirstRunCrashNo", LocalKeys.CrashReports, false, run.Flow.CrashAnswered);
                break;
            case FirstRunStep.Organize:
                await FillOrganize(into);
                break;
        }
    }

    // A yes or no that is kept on this PC and moves the flow on. The primary button is the answer
    // that fits the question: yes for the tray, no for crash reports, which are opt-in.
    void YesNo(StackPanel into, string bodyKey, string yesKey, string noKey, string setting, bool primaryYes, Action moveOn, Action<bool>? apply = null)
    {
        into.Children.Add(Note(Strings.Get(bodyKey)));
        Button Answer(string key, bool value) => Act(key, () =>
        {
            Ctx.Local.Set(setting, value);
            apply?.Invoke(value);
            moveOn();
            run.Moved();
            return Task.CompletedTask;
        }, primary: value == primaryYes);
        into.Children.Add(Row(Answer(yesKey, true), Answer(noKey, false)));
    }

    // Step 1

    void FillWelcome(StackPanel into)
    {
        into.Children.Add(Note(Strings.Get("FirstRunWelcomeBody")));
        foreach (var key in Promises) into.Children.Add(Line(Strings.Get(key)));
        into.Children.Add(Act("FirstRunStart", () =>
        {
            run.Flow.Begin();
            run.Moved();
            return Task.CompletedTask;
        }, primary: true));
    }

    // Step 2

    async Task FillAi(StackPanel into)
    {
        details.Clear();
        into.Children.Add(Note(Strings.Get("FirstRunAiBody")));

        into.Children.Add(Option(AiChoice.Hosted, "FirstRunAiHosted"));
        details[AiChoice.Hosted] = Line(Strings.Get("FirstRunAiHostedNotice"));

        var (main, vision) = await BuiltInModels();
        var servers = await Host.Read(c => c.AiFindLocalServers());
        // The saved choice may name an engine this computer no longer has.
        if (picked == AiChoice.Local && main is null || picked == AiChoice.Server && servers.Length == 0) picked = AiChoice.Hosted;
        var visionBox = new CheckBox();
        if (main is not null)
        {
            into.Children.Add(Option(AiChoice.Local, "FirstRunAiLocal"));
            var panel = new StackPanel { Spacing = 6, Children = { Line(string.Format(Strings.Get("FirstRunAiLocalModel"), main.Title, AiSection.Size(main.Bytes))) } };
            if (vision is not null)
            {
                visionBox.Content = string.Format(Strings.Get("FirstRunAiVision"), vision.Title, AiSection.Size(vision.Bytes));
                AutomationProperties.SetName(visionBox, Strings.Get("FirstRunAiVisionName"));
                panel.Children.Add(visionBox);
            }
            details[AiChoice.Local] = panel;
        }

        into.Children.Add(Option(AiChoice.Server, "FirstRunAiServer", servers.Length > 0));
        var serverBox = new ComboBox { ItemsSource = servers.Select(s => $"{s.Name} ({s.Base})").ToList(), SelectedIndex = servers.Length > 0 ? 0 : -1, MinWidth = 280 };
        AutomationProperties.SetName(serverBox, Strings.Get("FirstRunAiServerName"));
        details[AiChoice.Server] = servers.Length > 0 ? serverBox : Note(Strings.Get("FirstRunAiNoServer"));

        into.Children.Add(Option(AiChoice.Cloud, "FirstRunAiCloud"));
        Choice[] providers =
        [
            new(nameof(AiProvider.Anthropic), "Anthropic"),
            new(nameof(AiProvider.OpenAi), "OpenAI"),
            new(nameof(AiProvider.Gemini), "Google Gemini"),
            new(nameof(AiProvider.Mistral), "Mistral"),
            new(nameof(AiProvider.OpenRouter), "OpenRouter"),
        ];
        var provider = new ComboBox { Header = Strings.Get("AiProvider"), ItemsSource = providers, SelectedIndex = 0, MinWidth = 280 };
        var model = new TextBox { Header = Strings.Get("AiEngineModel"), MinWidth = 280 };
        var key = new PasswordBox { Header = Strings.Get("AiEngineKey"), MinWidth = 280 };
        AutomationProperties.SetName(provider, Strings.Get("AiProvider"));
        AutomationProperties.SetName(model, Strings.Get("AiEngineModel"));
        AutomationProperties.SetName(key, Strings.Get("AiEngineKey"));
        details[AiChoice.Cloud] = new StackPanel { Spacing = 8, Children = { provider, model, key, Note(Strings.Get("AiEngineKeyNote")) } };

        into.Children.Add(Option(AiChoice.Later, "FirstRunAiLater"));
        details[AiChoice.Later] = Note(Strings.Get("FirstRunAiLaterNote"));

        foreach (var detail in details.Values) into.Children.Add(detail);
        ShowDetails();
        into.Children.Add(Act("FirstRunContinue", async () =>
        {
            switch (picked)
            {
                case AiChoice.Local when main is not null:
                    _ = Download(main, visionBox.IsChecked == true ? vision : null);
                    break;
                case AiChoice.Server:
                    await UseServer(servers[serverBox.SelectedIndex]);
                    break;
                case AiChoice.Cloud:
                    await UseCloud(Enum.Parse<AiProvider>(((Choice)provider.SelectedItem).Value), provider.SelectedItem.ToString()!, model.Text.Trim(), key.Password);
                    break;
            }
            run.Flow.Choose(picked);
            run.Moved();
        }, primary: true));
    }

    RadioButton Option(AiChoice choice, string key, bool enabled = true)
    {
        var radio = new RadioButton { Content = Strings.Get(key), GroupName = "FirstRunAi", IsChecked = picked == choice, IsEnabled = enabled };
        AutomationProperties.SetName(radio, Strings.Get(key));
        radio.Checked += (_, _) =>
        {
            picked = choice;
            ShowDetails();
        };
        return radio;
    }

    void ShowDetails()
    {
        foreach (var (choice, detail) in details) detail.Visibility = choice == picked ? Visibility.Visible : Visibility.Collapsed;
    }

    // The model that fits this computer and the optional one that reads pictures, or none when
    // this build has no built-in engine.
    async Task<(AiModelInfo? Main, AiModelInfo? Vision)> BuiltInModels()
    {
        try
        {
            var tier = await Host.Read(c => c.AiRecommendedTier());
            var models = await Host.Read(c => c.AiModels());
            return (RecommendedModel(tier, models), models.FirstOrDefault(m => m.InCatalogue && m.Tier == AiTier.Vision));
        }
        catch (CoreException)
        {
            return (null, null);
        }
    }

    public static AiModelInfo? RecommendedModel(AiTier tier, IEnumerable<AiModelInfo> models) =>
        models.Where(m => m.InCatalogue && m.Tier == tier).OrderByDescending(m => m.Recommended).FirstOrDefault();

    static void UseOnAllTasks(Core core, string engineId)
    {
        foreach (var task in AiSection.Tasks) core.AiSetTaskEngine(task, engineId);
    }

    // Runs on the UI thread like the AI page's own download, since both change host.Downloading.
    async Task Download(AiModelInfo main, AiModelInfo? vision)
    {
        var host = Host;
        host.ModelFetch.Start();
        try
        {
            var before = await host.Read(FirstRunModel.TaskEngines);
            foreach (var wanted in new[] { main, vision }.OfType<AiModelInfo>().Where(m => !m.Installed))
            {
                host.Downloading.Add(wanted.Id);
                try
                {
                    await host.Read(c => c.AiDownloadModel(wanted.Id));
                }
                finally
                {
                    host.EndDownload(wanted.Id);
                }
            }
            await host.Write(AiSection.ModelQueue, c => c.AiLoadModel(main.Id));
            await SaveAi(c =>
            {
                foreach (var task in ModelCheck.TasksToPoint(FirstRunModel.TaskEngines(c), before)) c.AiSetTaskEngine(task, ModelCheck.BuiltIn);
            });
            run.Flow.PointedEngines();
            host.ModelFetch.Done();
        }
        catch (CoreException e)
        {
            // The AI page lists the model as missing and offers the download again.
            host.ModelFetch.Fail(e.Message);
        }
    }

    Task UseServer(AiLocalServer server)
    {
        var spec = new AiEngineSpec(AiProvider.OpenAiCompatible, server.Name, server.Models.FirstOrDefault() ?? "", server.Base, null, false);
        return SaveAi(c => UseOnAllTasks(c, c.AiAddEngine(spec).Id));
    }

    Task UseCloud(AiProvider kind, string label, string model, string key)
    {
        if (model.Length == 0 || key.Length == 0) throw new InvalidOperationException(Strings.Get("FirstRunAiCloudMissing"));
        var spec = new AiEngineSpec(kind, label, model, null, key, false);
        return SaveAi(c => UseOnAllTasks(c, c.AiAddEngine(spec).Id));
    }

    // Step 3

    void FillAccount(StackPanel into)
    {
        if (run.Flow.AccountId is not null)
        {
            into.Children.Add(Notice(string.Format(Strings.Get("FirstRunSetupFailed"), run.Flow.FailedState is { } state ? Strings.Get("FirstRunSetup" + state) : run.Flow.FailedDetail)));
            into.Children.Add(Row(
                Act("FirstRunTryAgain", TryAgain, primary: true),
                Act("FirstRunContinueWithoutSync", ContinueWithoutSync)));
            return;
        }

        into.Children.Add(Note(Strings.Get("FirstRunAccountBody")));
        var looked = account.Found is not null;
        var address = new TextBox { Header = Strings.Get("AddAccountAddress"), MinWidth = 320, IsEnabled = !looked };
        var name = new TextBox { Header = Strings.Get("AddAccountName"), MinWidth = 320 };
        var password = new PasswordBox { Header = Strings.Get("AccountsAppPassword"), MinWidth = 320 };
        AutomationProperties.SetName(address, Strings.Get("AddAccountAddress"));
        AutomationProperties.SetName(name, Strings.Get("AddAccountName"));
        AutomationProperties.SetName(password, Strings.Get("AccountsAppPassword"));
        AutomationProperties.SetAutomationId(address, "FirstRunAddress");
        into.Children.Add(address);
        into.Children.Add(name);
        if (looked)
        {
            if (account.Help is { } help) into.Children.Add(HelpSteps(help));
            if (account.NeedsPassword) into.Children.Add(password);
            // Settings found through DNS are not verified: the person sees the servers before the password goes there.
            if (account.Found!.NeedsConfirmation)
                into.Children.Add(Note(string.Format(Strings.Get("AddAccountConfirmServer"), account.Found.Server.ImapHost, account.Found.Server.SmtpHost)));
        }
        if (looked) into.Children.Add(Act("FirstRunChangeAddress", async () =>
        {
            account.Reset();
            await Rebuild();
        }));
        into.Children.Add(Act(looked ? (account.Found!.NeedsConfirmation ? "AddAccountConfirmAdd" : "AddAccountAdd") : "AddAccountContinue", async () =>
        {
            if (!looked)
            {
                if (!await account.Discover(address.Text.Trim())) throw new InvalidOperationException(Strings.Get("AddAccountNotFound"));
                await Rebuild();
                return;
            }
            var added = await account.Add(address.Text.Trim(), name.Text.Trim(), password.Password);
            await Added(added.Account.Id, AccountOutcome.Of(added.Settings));
        }, primary: true));
#if FIXTURE
        into.Children.Add(Act("FirstRunDemoAccount", AddDemoAccount));
#endif
    }

    static UIElement HelpSteps(AppPasswordHelp help)
    {
        var panel = new StackPanel { Spacing = 4 };
        for (var i = 0; i < help.Steps.Length; i++) panel.Children.Add(Line($"{i + 1}. {help.Steps[i]}"));
        if (Uri.TryCreate(help.Url, UriKind.Absolute, out var uri)) panel.Children.Add(InlineLink(uri));
        return panel;
    }

    // The account exists whatever its settings sync came to, so the hosted or cloud allowance
    // the person asked for in step 2 is written now and not before.
    async Task Added(string accountId, AccountOutcome outcome)
    {
        run.Flow.AccountAdded(accountId, outcome);
        try
        {
            await run.Flow.ApplyAfterAccount((id, on) => SaveAi(c => c.AiSetAccountAllowsCloud(id, on)));
        }
        finally
        {
            run.Moved();
        }
    }

    async Task TryAgain()
    {
        run.Flow.SetupRetried(AccountOutcome.Of(await Save(c => c.SetupSettings())));
        run.Moved();
    }

    Task ContinueWithoutSync()
    {
        run.Flow.ContinueWithoutSync();
        run.Moved();
        return Task.CompletedTask;
    }

#if FIXTURE
    // A demo account stands in for a mail server in UI tests; ALAZY_FIXTURE_FIRSTRUN says what its settings
    // sync came to: created (the default), failed or none; mustjoin makes the account a second device of a
    // demo mailbox that already has a key, so the core itself answers that it has to join.
    async Task AddDemoAccount()
    {
        var wanted = Environment.GetEnvironmentVariable("ALAZY_FIXTURE_FIRSTRUN");
        var (id, outcome) = await Host.Read(c =>
        {
            var made = c.AddAccount(new AccountSetup("me@demo.test", "Me", ProviderKind.Local, null, null, null, false));
            AccountOutcome result;
            if (wanted == "mustjoin")
            {
                result = FixtureLaunch.NoKeyOutcome(c, made.Account.Id);
            }
            else
            {
                c.SeedDemoMailbox(made.Account.Id, 20);
                result = wanted switch
                {
                    "failed" => new AccountOutcome.Failed("the mail server did not answer"),
                    "none" => new AccountOutcome.NoSync(),
                    _ => new AccountOutcome.Created("DEMO-RECOVERY-CODE"),
                };
            }
            return (made.Account.Id, result);
        });
        await Added(id, outcome);
    }
#endif

    // The new device of an account that already keeps its settings: ask the others, or use the code.
    async Task FillJoin(StackPanel into)
    {
        into.Children.Add(Note(Strings.Get("FirstRunJoinBody")));
        into.Children.Add(await JoinThisDevice(Joined));
        into.Children.Add(Recover(Joined));
        into.Children.Add(Act("FirstRunContinueWithoutSync", ContinueWithoutSync));
    }

    async Task Joined()
    {
        if (await Host.Read(c => c.SettingsState()) != SettingsState.Ready) return;
        run.Flow.Joined(backupPossible: true);
        run.Moved();
    }

    // Step 5

    void FillBackup(StackPanel into)
    {
        var code = run.Flow.RecoveryCode;
        if (code is not null)
        {
            into.Children.Add(Note(Strings.Get("FirstRunBackupBody")));
            into.Children.Add(RecoveryCodePanel(code, Act("FirstRunBackupPrint", () => RecoveryPrint.Show(Ctx.Window, code))));
            into.Children.Add(Act("FirstRunBackupKept", Done, primary: true));
            return;
        }

        if (shown is null)
        {
            into.Children.Add(Note(Strings.Get("FirstRunBackupNone")));
            into.Children.Add(Row(
                Act("FirstRunBackupNew", async () =>
                {
                    shown = await backup.Devices();
                    await Rebuild();
                }, primary: true),
                Act("FirstRunBackupLater", Done)));
            return;
        }

        into.Children.Add(Note(Strings.Get("FirstRunBackupDevices")));
        if (devicesChanged) into.Children.Add(Notice(Strings.Get("FirstRunBackupChanged")));
        foreach (var device in shown)
            into.Children.Add(Line(device.IsThisDevice ? $"{device.Name} ({Strings.Get("DevicesThisDevice")})" : device.Name.Length > 0 ? device.Name : Strings.Get("FirstRunBackupUnknown")));
        if (BackupOffer.WouldLose(shown) is var lost and > 0)
            into.Children.Add(Notice(string.Format(Strings.Get(lost == 1 ? "FirstRunBackupLosesOne" : "FirstRunBackupLoses"), lost)));
        var listed = shown;
        into.Children.Add(Row(
            Act("FirstRunBackupMake", async () =>
            {
                var (made, changed) = await backup.Reissue(listed);
                devicesChanged = changed is not null;
                if (changed is not null) shown = changed;
                if (made is not null) run.Flow.CodeMade(made);
                await Rebuild();
            }, primary: true),
            Act("FirstRunBackupLater", Done)));
    }

    Task Done()
    {
        run.Flow.BackupDone();
        run.Moved();
        return Task.CompletedTask;
    }

    // Step 9

    async Task FillOrganize(StackPanel into)
    {
        downloadLine = null;
        var folders = await Host.Read(c => c.Accounts().SelectMany(a => c.Folders(a.Id).Select(f => (AccountId: a.Id, Folder: f.Name))).ToList());
        if (!run.Download.Finished(folders))
        {
            into.Children.Add(Note(Strings.Get("FirstRunOrganizeWaiting")));
            downloadLine = Caption(DownloadText());
            into.Children.Add(downloadLine);
            into.Children.Add(Act("FirstRunOrganizeLater", Finish));
            return;
        }
        switch (await FirstRunModel.State(Host, run.Flow))
        {
            case ModelFetchState.Running:
                into.Children.Add(Note(Strings.Get("FirstRunOrganizeModelRunning")));
                into.Children.Add(Act("FirstRunOrganizeLater", Finish));
                return;
            case ModelFetchState.Failed:
                into.Children.Add(Notice(string.Format(Strings.Get("FirstRunOrganizeModelFailed"), FirstRunModel.Failure(Host))));
                into.Children.Add(Act("FirstRunOrganizeLater", Finish));
                return;
        }
        into.Children.Add(Note(Strings.Get("FirstRunOrganizeBody")));
        into.Children.Add(Row(
            Act("FirstRunOrganizeOpen", async () =>
            {
                await Finish();
                Ctx.OpenOrganize();
            }, primary: true),
            Act("FirstRunOrganizeLater", Finish)));
    }

    string DownloadText() => run.Download.Latest is var (done, total) && total > 0
        ? string.Format(Strings.Get("FirstRunOrganizeProgress"), done, total)
        : Strings.Get("FirstRunOrganizeStarting");

    Task Finish()
    {
        run.Flow.Finished();
        run.Moved();
        return Task.CompletedTask;
    }
}
