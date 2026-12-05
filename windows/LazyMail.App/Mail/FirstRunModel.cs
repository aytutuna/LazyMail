using uniffi.lazymail_core;

namespace LazyMail;

static class FirstRunModel
{
    // Whether the first run still waits for the built-in model, read from the core each time. The
    // task engines are pointed at it once, the first time it is found installed, wherever it came from.
    public static async Task<ModelFetchState> State(CoreHost host, FirstRunFlow flow)
    {
        if (!flow.Active || flow.Ai != AiChoice.Local) return ModelFetchState.None;
        var running = host.ModelFetch.State == ModelFetchState.Running;
        try
        {
            var tier = await host.Read(c => c.AiRecommendedTier());
            var models = await host.Read(c => c.AiModels());
            if (FirstRunSection.RecommendedModel(tier, models) is not { } main) return ModelFetchState.None;
            if (main.Installed && !running && !flow.EnginesPointed)
            {
                await host.Write(SettingsSection.AiQueue, c =>
                {
                    foreach (var task in AiSection.Tasks) c.AiSetTaskEngine(task, "builtin");
                });
                flow.PointedEngines();
            }
            return flow.ModelState(running, main.Installed);
        }
        catch (CoreException)
        {
            return running ? ModelFetchState.Running : ModelFetchState.None;
        }
    }

    public static string Failure(CoreHost host) => host.ModelFetch.Failure ?? Strings.Get("FirstRunModelInterrupted");
}
