using uniffi.lazymail_core;

namespace LazyMail;

static class FirstRunModel
{
    static ModelSource Source(CoreHost host) => new(
        async () =>
        {
            var tier = await host.Read(c => c.AiRecommendedTier());
            var models = await host.Read(c => c.AiModels());
            return FirstRunSection.RecommendedModel(tier, models);
        },
        id => host.Write(AiSection.ModelQueue, c => c.AiLoadModel(id)),
        tasks => host.Write(SettingsSection.AiQueue, c =>
        {
            foreach (var task in tasks) c.AiSetTaskEngine(task, ModelCheck.BuiltIn);
        }),
        async () => await host.Read(TaskEngines),
        () => host.DownloadsEnded);

    public static IReadOnlyDictionary<string, string> TaskEngines(Core core) =>
        core.AiTaskEngines().ToDictionary(t => t.Task, t => t.EngineId);

    // Whether the first run still waits for the built-in model, read from the core.
    public static Task<ModelFetchState> State(CoreHost host, FirstRunFlow flow) => ModelCheck.Run(host.ModelFetch, flow, Source(host));

    public static Task Resume(CoreHost host) => ModelCheck.Resume(host.ModelFetch, Source(host));

    public static string Failure(CoreHost host) => host.ModelFetch.Failure ?? Strings.Get("FirstRunModelInterrupted");
}
