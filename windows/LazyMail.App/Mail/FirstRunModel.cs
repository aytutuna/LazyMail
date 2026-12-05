using uniffi.lazymail_core;

namespace LazyMail;

static class FirstRunModel
{
    // Whether the first run still waits for the built-in model, read from the core.
    public static Task<ModelFetchState> State(CoreHost host, FirstRunFlow flow) => ModelCheck.Run(host.ModelFetch, flow, new ModelSource(
        async () =>
        {
            var tier = await host.Read(c => c.AiRecommendedTier());
            var models = await host.Read(c => c.AiModels());
            return FirstRunSection.RecommendedModel(tier, models);
        },
        id => host.Write(AiSection.ModelQueue, c => c.AiLoadModel(id)),
        () => host.Write(SettingsSection.AiQueue, c =>
        {
            foreach (var task in AiSection.Tasks) c.AiSetTaskEngine(task, "builtin");
        }),
        () => host.Downloading.Count));

    public static string Failure(CoreHost host) => host.ModelFetch.Failure ?? Strings.Get("FirstRunModelInterrupted");
}
