using uniffi.lazymail_core;

namespace LazyMail;

// What the first run reads and does with the built-in model; the app backs these with the core.
sealed record ModelSource(Func<Task<AiModelInfo?>> Main, Func<string, Task> Load, Func<Task> PointEngines, Func<int> Downloads);

// The task engines are pointed at the built-in model once, the first time it is found installed and
// loaded, wherever it came from. A model that is installed but not loaded, as after a restart, is
// loaded first: the core accepts the engine with no model behind it and every task would then fail.
static class ModelCheck
{
    public static async Task<ModelFetchState> Run(ModelFetch fetch, FirstRunFlow flow, ModelSource source)
    {
        if (!flow.Active || flow.Ai != AiChoice.Local) return ModelFetchState.None;
        if (fetch.State == ModelFetchState.Running) return ModelFetchState.Running;
        if (flow.EnginesPointed) return ModelFetchState.None;
        await fetch.Gate.WaitAsync();
        try
        {
            var key = (fetch.State, source.Downloads());
            if (fetch.Checked is { } seen && (seen.Fetch, seen.Downloads) == key) return seen.Result;
            var result = await Check(fetch, flow, source);
            fetch.Checked = (key.Item1, key.Item2, result);
            return result;
        }
        catch (CoreException)
        {
            return ModelFetchState.None;
        }
        finally
        {
            fetch.Gate.Release();
        }
    }

    static async Task<ModelFetchState> Check(ModelFetch fetch, FirstRunFlow flow, ModelSource source)
    {
        if (await source.Main() is not { } main) return ModelFetchState.None;
        if (main.Installed)
        {
            if (!main.Loaded)
            {
                try
                {
                    await source.Load(main.Id);
                }
                catch (CoreException e)
                {
                    fetch.Note(e.Message);
                    return ModelFetchState.Failed;
                }
            }
            await source.PointEngines();
            flow.PointedEngines();
        }
        return flow.ModelState(false, main.Installed);
    }
}
