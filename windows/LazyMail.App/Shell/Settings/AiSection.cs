using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class AiSection(SettingsContext ctx) : AiPanels(ctx, "SettingsAi")
{
    // The kinds of task the engines are chosen for: Organize, rules and the daily digest.
    static readonly string[] Tasks = ["organize", "rules", "digest"];

    // Progress lines of the downloads running now, kept so an event updates one line and not the whole page.
    readonly Dictionary<string, TextBlock> progress = [];

    readonly HashSet<string> downloading = [];

    protected override bool Wants(CoreEvent e) => e is CoreEvent.AiSignedOut or CoreEvent.AiAllowance;

    protected override async Task Handle(CoreEvent e)
    {
        if (e is CoreEvent.AiDownload d && progress.TryGetValue(d.Model, out var line))
        {
            line.Text = d.Total is { } total && total > 0
                ? string.Format(Strings.Get("AiDownloading"), Size(d.Done), Size(total))
                : string.Format(Strings.Get("AiDownloadingUnknown"), Size(d.Done));
            return;
        }
        await base.Handle(e);
    }

    protected override async Task Fill(StackPanel into)
    {
        progress.Clear();
        var engines = await Host.Read(c => c.AiEngines());

        into.Children.Add(Heading("AiHosted"));
        into.Children.Add(await Hosted());

        into.Children.Add(Heading("AiEngines"));
        foreach (var engine in engines) into.Children.Add(EngineCard(engine));
        into.Children.Add(Row(Act("AiFindLocal", FindLocal), Act("AiAddCloud", AddCloud)));

        into.Children.Add(Heading("AiTaskEngines"));
        into.Children.Add(Note(Strings.Get("AiTaskEnginesBody")));
        var chosen = (await Host.Read(c => c.AiTaskEngines())).ToDictionary(t => t.Task, t => t.EngineId);
        List<Choice> options = [.. engines.Select(e => new Choice(e.Id, e.Label))];
        foreach (var task in Tasks)
        {
            var picker = Pick("AiTask" + task, options, chosen.GetValueOrDefault(task, "hosted"), value => SaveAi(c => c.AiSetTaskEngine(task, value)));
            into.Children.Add(picker);
        }

        into.Children.Add(Heading("AiCloudRules"));
        into.Children.Add(await CloudRules());

        into.Children.Add(Heading("AiLog"));
        into.Children.Add(await AiLog());

        into.Children.Add(Heading("AiModels"));
        into.Children.Add(await Models());
    }

    async Task<UIElement> Hosted()
    {
        var panel = new StackPanel { Spacing = 4 };
        if (Host.State.AiSignedOut)
        {
            panel.Children.Add(Line(Strings.Get("AlazySignedOut")));
        }
        else if (await Host.Read(c => c.AiHostedAllowance()) is { } allowance)
        {
            panel.Children.Add(Line(allowance.RemainingMicrousd is { } left
                ? string.Format(Strings.Get("AiAllowanceLeft"), $"{left / 1_000_000.0:F2}")
                : Strings.Get("AlazyPlan")));
        }
        else
        {
            panel.Children.Add(Line(Strings.Get("AlazyNoUseYet")));
        }
        var cost = await Host.Read(c => c.AiMonthCost(null));
        panel.Children.Add(Note(string.Format(Strings.Get("AiMonthCost"), $"{cost.Local:F2}", $"{cost.Hosted:F2}", $"{cost.Cloud:F2}")));
        return panel;
    }

    UIElement EngineCard(AiEngineInfo engine)
    {
        var card = new StackPanel { Spacing = 4, Padding = new Thickness(0, 4, 0, 8) };
        card.Children.Add(new TextBlock { Text = engine.Label, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        var where = engine.Address is null ? Strings.Get("AiClass" + engine.Class) : $"{Strings.Get("AiClass" + engine.Class)}, {engine.Address}";
        card.Children.Add(Note($"{where} - {engine.Model} - {Status(engine.Status)}"));
        var buttons = Row(Act("AiTest", () => TestEngine(engine), name: string.Format(Strings.Get("AiTestNamed"), engine.Label)));
        if (engine.Provider is not null)
            buttons.Children.Add(Act("AiRemove", () => RemoveEngine(engine), name: string.Format(Strings.Get("AiRemoveNamed"), engine.Label)));
        card.Children.Add(buttons);
        return card;
    }

    static string Status(AiEngineStatus status) => status switch
    {
        AiEngineStatus.Ready => Strings.Get("AiStatusReady"),
        AiEngineStatus.SignedOut => Strings.Get("AiStatusSignedOut"),
        AiEngineStatus.NeedsModel => Strings.Get("AiStatusNeedsModel"),
        AiEngineStatus.Unavailable u => string.Format(Strings.Get("AiStatusUnavailable"), u.Reason),
        _ => "",
    };

    async Task TestEngine(AiEngineInfo engine)
    {
        var result = await Host.Read(c => c.AiTestEngine(engine.Id));
        var text = result.Ok
            ? string.Format(Strings.Get("AiTestOk"), result.Millis)
            : string.Format(Strings.Get("AiTestFailed"), result.Failure ?? result.FailureCode ?? "");
        await Tell("AiTest", text);
        await Rebuild();
    }

    async Task RemoveEngine(AiEngineInfo engine)
    {
        if (!await Ask("AiRemove", string.Format(Strings.Get("AiRemoveAsk"), engine.Label), "AiRemove")) return;
        await SaveAi(c => c.AiRemoveEngine(engine.Id));
        await Rebuild();
    }

    // Ollama and LM Studio on this computer, offered once found.
    async Task FindLocal()
    {
        var servers = await Host.Read(c => c.AiFindLocalServers());
        if (servers.Length == 0)
        {
            await Tell("AiFindLocal", Strings.Get("AiNoLocal"));
            return;
        }
        var panel = new StackPanel { Spacing = 8 };
        AiLocalServer? picked = null;
        ContentDialog? dialog = null;
        foreach (var server in servers)
        {
            panel.Children.Add(Line($"{server.Name}  {server.Base}  {string.Join(", ", server.Models.Take(5))}"));
            var add = new Button { Content = string.Format(Strings.Get("AiAddServerNamed"), server.Name) };
            AutomationProperties.SetName(add, string.Format(Strings.Get("AiAddServerNamed"), server.Name));
            add.Click += (_, _) =>
            {
                picked = server;
                dialog?.Hide();
            };
            panel.Children.Add(add);
        }
        dialog = new ContentDialog
        {
            XamlRoot = Root,
            RequestedTheme = Appearance.ThemeOf(Root),
            Title = Strings.Get("AiFindLocal"),
            Content = new ScrollViewer { Content = panel, MaxHeight = 420 },
            CloseButtonText = Strings.Get("Cancel"),
        };
        await dialog.ShowAsync();
        if (picked is null) return;
        var spec = new AiEngineSpec(AiProvider.OpenAiCompatible, picked.Name, picked.Models.FirstOrDefault() ?? "", picked.Base, null, false);
        await SaveAi(c => c.AiAddEngine(spec));
        await Rebuild();
    }

    // An engine with the person's own key, or at an address they run.
    async Task AddCloud()
    {
        Choice[] providers =
        [
            new(nameof(AiProvider.Anthropic), "Anthropic"),
            new(nameof(AiProvider.OpenAi), "OpenAI"),
            new(nameof(AiProvider.Gemini), "Google Gemini"),
            new(nameof(AiProvider.Mistral), "Mistral"),
            new(nameof(AiProvider.OpenRouter), "OpenRouter"),
            new(nameof(AiProvider.OpenAiCompatible), Strings.Get("AiProviderCompatible")),
        ];
        var provider = new ComboBox { Header = Strings.Get("AiProvider"), ItemsSource = providers, SelectedIndex = 0, MinWidth = 280 };
        var label = new TextBox { Header = Strings.Get("AiEngineLabel"), MinWidth = 280 };
        var model = new TextBox { Header = Strings.Get("AiEngineModel"), MinWidth = 280 };
        var address = new TextBox { Header = Strings.Get("AiEngineAddress"), MinWidth = 280 };
        var key = new PasswordBox { Header = Strings.Get("AiEngineKey"), MinWidth = 280 };
        var plain = new CheckBox { Content = Strings.Get("AiEnginePlainHttp") };
        foreach (var (box, name) in new (Control, string)[] { (provider, "AiProvider"), (label, "AiEngineLabel"), (model, "AiEngineModel"), (address, "AiEngineAddress"), (key, "AiEngineKey"), (plain, "AiEnginePlainHttp") })
            AutomationProperties.SetName(box, Strings.Get(name));
        var content = new StackPanel { Spacing = 8, Children = { provider, label, model, address, key, plain, Note(Strings.Get("AiEngineKeyNote")) } };
        if (!await Dialog(Strings.Get("AiAddCloud"), content, "AiAdd", "Cancel")) return;

        var kind = Enum.Parse<AiProvider>(((Choice)provider.SelectedItem).Value);
        var spec = new AiEngineSpec(kind, label.Text.Trim(), model.Text.Trim(),
            address.Text.Trim().Length > 0 ? address.Text.Trim() : null,
            key.Password.Length > 0 ? key.Password : null, plain.IsChecked == true);
        await SaveAi(c => c.AiAddEngine(spec));
        await Rebuild();
    }

    async Task<UIElement> Models()
    {
        var panel = new StackPanel { Spacing = 8 };
        AiHardware hardware;
        AiModelInfo[] models;
        try
        {
            hardware = await Host.Read(c => c.AiHardware());
            models = await Host.Read(c => c.AiModels());
        }
        catch (CoreException.Unsupported)
        {
            // No built-in engine on this build; the rest of the page still works.
            panel.Children.Add(Note(Strings.Get("AiModelsUnsupported")));
            return panel;
        }
        var memory = hardware.GpuTotalBytes is { } gpu
            ? string.Format(Strings.Get("AiHardwareGpu"), Size(gpu), Size(hardware.RamTotalBytes))
            : string.Format(Strings.Get("AiHardwareRam"), Size(hardware.RamTotalBytes));
        panel.Children.Add(Note(memory));
        foreach (var model in models) panel.Children.Add(ModelCard(model));

        var link = new TextBox { Header = Strings.Get("AiModelLink"), MinWidth = 380 };
        AutomationProperties.SetName(link, Strings.Get("AiModelLink"));
        panel.Children.Add(Note(Strings.Get("AiModelLinkNote")));
        panel.Children.Add(link);
        panel.Children.Add(Act("AiModelLinkDownload", async () =>
        {
            var typed = link.Text.Trim();
            await Host.Read(c => c.AiDownloadLink(typed));
            await Rebuild();
        }));
        return panel;
    }

    UIElement ModelCard(AiModelInfo model)
    {
        var card = new StackPanel { Spacing = 4, Padding = new Thickness(0, 4, 0, 8) };
        var title = model.Title;
        if (model.Recommended) title += " - " + Strings.Get("AiModelRecommended");
        card.Children.Add(new TextBlock { Text = title, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        var detail = $"{Size(model.Bytes)} - {model.Licence}";
        if (model.Tier is { } tier) detail += " - " + Strings.Get("AiTier" + tier);
        if (model.Loaded) detail += " - " + Strings.Get("AiModelLoaded");
        else if (model.Installed) detail += " - " + Strings.Get("AiModelInstalled");
        if (!model.InCatalogue) detail += " - " + Strings.Get("AiModelOwnLicence");
        card.Children.Add(Note(detail));

        var line = Note("");
        progress[model.Id] = line;
        card.Children.Add(line);

        var buttons = Row();
        if (!model.Installed && model.InCatalogue)
        {
            buttons.Children.Add(Act("AiModelDownload", () => Download(model), name: string.Format(Strings.Get("AiModelDownloadNamed"), model.Title)));
            if (downloading.Contains(model.Id))
                buttons.Children.Add(Act("AiModelCancel", () => Host.Read(c => c.AiCancelDownload(model.Id)), name: string.Format(Strings.Get("AiModelCancelNamed"), model.Title)));
        }
        if (model.Installed && !model.Loaded)
            buttons.Children.Add(Act("AiModelLoad", () => Load(model), name: string.Format(Strings.Get("AiModelLoadNamed"), model.Title)));
        if (model.Installed)
            buttons.Children.Add(Act("AiModelDelete", () => Delete(model), name: string.Format(Strings.Get("AiModelDeleteNamed"), model.Title)));
        card.Children.Add(buttons);
        return card;
    }

    async Task Download(AiModelInfo model)
    {
        downloading.Add(model.Id);
        try
        {
            _ = Rebuild();
            await Host.Read(c => c.AiDownloadModel(model.Id));
        }
        finally
        {
            downloading.Remove(model.Id);
            await Rebuild();
        }
    }

    // Loading and deleting change which model is in use, so they go in order. Downloads and their cancel stay
    // unqueued: the core refuses a second download of the same model, and a queued cancel would wait for it.
    const string ModelQueue = "ai-models";

    async Task Load(AiModelInfo model)
    {
        var loaded = await Host.Write(ModelQueue, c => c.AiLoadModel(model.Id));
        var text = string.Format(Strings.Get(loaded.OnGpu ? "AiModelLoadedGpu" : "AiModelLoadedCpu"), loaded.Label);
        if (loaded.LicenceIsTheirs) text += "\n\n" + Strings.Get("AiModelOwnLicence");
        await Tell("AiModelLoad", text);
        await Rebuild();
    }

    async Task Delete(AiModelInfo model)
    {
        if (!await Ask("AiModelDelete", string.Format(Strings.Get("AiModelDeleteAsk"), model.Title), "AiModelDelete")) return;
        await Host.Write(ModelQueue, c => c.AiDeleteModel(model.Id));
        await Rebuild();
    }

    static string Size(ulong bytes) => bytes >= 1L << 30 ? $"{bytes / (double)(1L << 30):F1} GB" : $"{bytes / (double)(1L << 20):F0} MB";
}
