using uniffi.lazymail_core;

namespace LazyMail;

// What the first run reads and does with the built-in model; the app backs these with the core.
sealed record ModelSource(
    Func<Task<AiModelInfo?>> Main,
    Func<string, Task> Load,
    Func<IReadOnlyList<string>, Task> PointEngines,
    Func<Task<IReadOnlyDictionary<string, string>>> TaskEngines,
    Func<int> DownloadsEnded);

// The task engines are pointed at the built-in model once, the first time it is found installed and
// loaded, wherever it came from. A model that is installed but not loaded, as after a restart, is
// loaded first: the core accepts the engine with no model behind it and every task would then fail.
static class ModelCheck
{
    public static async Task<ModelFetchState> Run(ModelFetch fetch, FirstRunFlow flow, ModelSource source)
    {
        if (!flow.Active || flow.Ai != AiChoice.Local) return fetch.State;
        if (fetch.State == ModelFetchState.Running) return ModelFetchState.Running;
        if (flow.EnginesPointed) return ModelFetchState.None;
        await fetch.Gate.WaitAsync();
        try
        {
            var key = (fetch.State, source.DownloadsEnded());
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

    // At launch, a built-in model that is installed but not loaded is loaded when a task uses it, since
    // the core keeps the engine choice across a restart but not the loaded model. A failure is shown
    // through the fetch state, as the first run's own load failure is.
    public static async Task Resume(ModelFetch fetch, ModelSource source)
    {
        if (fetch.State == ModelFetchState.Running) return;
        await fetch.Gate.WaitAsync();
        try
        {
            if (!(await source.TaskEngines()).Values.Contains(BuiltIn)) return;
            if (await source.Main() is not { Installed: true, Loaded: false } main) return;
            await source.Load(main.Id);
        }
        catch (CoreException e)
        {
            fetch.Fail(e.Message);
        }
        finally
        {
            fetch.Gate.Release();
        }
    }

    internal const string BuiltIn = "builtin";

    internal static readonly string[] Tasks = ["organize", "rules", "digest"];

    // The tasks still on what they were when the model was asked for (the hosted default unless the
    // caller says otherwise); a task the person has given another engine since is left alone.
    public static string[] TasksToPoint(IReadOnlyDictionary<string, string> current, IReadOnlyDictionary<string, string> expected) =>
        [.. Tasks.Where(t => current.GetValueOrDefault(t, "hosted") == expected.GetValueOrDefault(t, "hosted"))];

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
            await source.PointEngines(TasksToPoint(await source.TaskEngines(), new Dictionary<string, string>()));
            flow.PointedEngines();
        }
        return flow.ModelState(false, main.Installed);
    }
}
