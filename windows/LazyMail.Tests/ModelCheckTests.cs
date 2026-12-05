using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class ModelCheckTests
{
    sealed class Fake(bool installed, bool loaded)
    {
        public bool Installed = installed;
        public bool Loaded = loaded;
        public bool LoadFails;
        public int Reads, Loads, Points, Downloads;
        public List<string> Order = [];
        public Dictionary<string, string> Tasks = [];
        public string[] Pointed = [];

        public ModelSource Source => new(
            () =>
            {
                Reads++;
                return Task.FromResult<AiModelInfo?>(new AiModelInfo("m", "M", true, null, "", 1, Installed, Loaded, true));
            },
            _ =>
            {
                Loads++;
                Order.Add("load");
                if (LoadFails) throw new CoreException.Invalid("no memory");
                Loaded = true;
                return Task.CompletedTask;
            },
            tasks =>
            {
                Points++;
                Pointed = [.. tasks];
                Order.Add("point");
                return Task.CompletedTask;
            },
            () => Task.FromResult<IReadOnlyDictionary<string, string>>(Tasks),
            () => Downloads);
    }

    static FirstRunFlow Local() => FirstRunFlow.Open("Tray", "Local", "a1", SettingsState.Ready, _ => { });

    [Fact]
    public async Task AModelInstalledButNotLoadedIsLoadedBeforeTheEnginesPointAtIt()
    {
        var fake = new Fake(true, false);
        var flow = Local();
        Assert.Equal(ModelFetchState.None, await ModelCheck.Run(new ModelFetch(), flow, fake.Source));
        Assert.Equal(["load", "point"], fake.Order);
        Assert.True(flow.EnginesPointed);
    }

    [Fact]
    public async Task ALoadedModelIsNotLoadedAgain()
    {
        var fake = new Fake(true, true);
        await ModelCheck.Run(new ModelFetch(), Local(), fake.Source);
        Assert.Equal(0, fake.Loads);
        Assert.Equal(1, fake.Points);
    }

    [Fact]
    public async Task AFailedLoadLeavesTheEnginesAloneAndSaysWhy()
    {
        var fake = new Fake(true, false) { LoadFails = true };
        var fetch = new ModelFetch();
        var flow = Local();
        Assert.Equal(ModelFetchState.Failed, await ModelCheck.Run(fetch, flow, fake.Source));
        Assert.Equal(0, fake.Points);
        Assert.False(flow.EnginesPointed);
        Assert.Contains("no memory", fetch.Failure);
        // The same answer comes back without trying again until something changes.
        Assert.Equal(ModelFetchState.Failed, await ModelCheck.Run(fetch, flow, fake.Source));
        Assert.Equal(1, fake.Loads);
    }

    [Fact]
    public async Task AModelThatIsMissingWaitsAndIsNotReadAgainUntilADownloadChanges()
    {
        var fake = new Fake(false, false);
        var fetch = new ModelFetch();
        var flow = Local();
        Assert.Equal(ModelFetchState.Failed, await ModelCheck.Run(fetch, flow, fake.Source));
        await ModelCheck.Run(fetch, flow, fake.Source);
        Assert.Equal(1, fake.Reads);
        fake.Downloads = 1;
        await ModelCheck.Run(fetch, flow, fake.Source);
        Assert.Equal(2, fake.Reads);
    }

    [Fact]
    public async Task OnceTheEnginesArePointedTheCoreIsNotReadAtAll()
    {
        var fake = new Fake(true, true);
        var fetch = new ModelFetch();
        var flow = Local();
        await ModelCheck.Run(fetch, flow, fake.Source);
        fake.Reads = 0;
        Assert.Equal(ModelFetchState.None, await ModelCheck.Run(fetch, flow, fake.Source));
        Assert.Equal(0, fake.Reads);
    }

    [Fact]
    public async Task ARunningFetchIsNotReadEither()
    {
        var fake = new Fake(true, false);
        var fetch = new ModelFetch();
        fetch.Start();
        Assert.Equal(ModelFetchState.Running, await ModelCheck.Run(fetch, Local(), fake.Source));
        Assert.Equal(0, fake.Reads);
    }

    [Fact]
    public async Task OverlappingChecksReadOnce()
    {
        var fake = new Fake(true, false);
        var fetch = new ModelFetch();
        var flow = Local();
        await Task.WhenAll(Enumerable.Range(0, 5).Select(_ => ModelCheck.Run(fetch, flow, fake.Source)));
        Assert.Equal(1, fake.Reads);
        Assert.Equal(1, fake.Points);
    }

    [Fact]
    public async Task OnlyTasksStillOnTheHostedDefaultArePointedAtTheModel()
    {
        var fake = new Fake(true, true) { Tasks = { ["rules"] = "my-ollama", ["digest"] = "hosted" } };
        await ModelCheck.Run(new ModelFetch(), Local(), fake.Source);
        Assert.Equal(["organize", "digest"], fake.Pointed);
    }

    [Fact]
    public void ATaskKeepsItsEngineWhenItChangedSinceTheDownloadStarted()
    {
        var before = new Dictionary<string, string> { ["organize"] = "my-ollama" };
        var now = new Dictionary<string, string> { ["organize"] = "my-ollama", ["rules"] = "cloud-1" };
        Assert.Equal(["organize", "digest"], ModelCheck.TasksToPoint(now, before));
    }

    [Fact]
    public async Task AFailedLoadIsTriedAgainOnceADownloadHasEnded()
    {
        var fake = new Fake(true, false) { LoadFails = true };
        var fetch = new ModelFetch();
        var flow = Local();
        Assert.Equal(ModelFetchState.Failed, await ModelCheck.Run(fetch, flow, fake.Source));
        fake.LoadFails = false;
        fake.Downloads = 1;
        Assert.Equal(ModelFetchState.None, await ModelCheck.Run(fetch, flow, fake.Source));
        Assert.True(flow.EnginesPointed);
    }

    [Fact]
    public async Task ResumeLoadsAnInstalledModelThatATaskUses()
    {
        var fake = new Fake(true, false) { Tasks = { ["organize"] = "builtin" } };
        await ModelCheck.Resume(new ModelFetch(), fake.Source);
        Assert.Equal(1, fake.Loads);
        Assert.Equal(0, fake.Points);
    }

    [Fact]
    public async Task ResumeLeavesTheModelAloneWhenNoTaskUsesIt()
    {
        var fake = new Fake(true, false) { Tasks = { ["organize"] = "hosted" } };
        await ModelCheck.Resume(new ModelFetch(), fake.Source);
        Assert.Equal(0, fake.Loads);
        Assert.Equal(0, fake.Reads);
    }

    [Fact]
    public async Task ResumeSkipsAModelThatIsLoadedOrMissing()
    {
        var loaded = new Fake(true, true) { Tasks = { ["rules"] = "builtin" } };
        await ModelCheck.Resume(new ModelFetch(), loaded.Source);
        var missing = new Fake(false, false) { Tasks = { ["rules"] = "builtin" } };
        await ModelCheck.Resume(new ModelFetch(), missing.Source);
        Assert.Equal(0, loaded.Loads + missing.Loads);
    }

    [Fact]
    public async Task AFailedResumeIsShownThroughTheFetchState()
    {
        var fake = new Fake(true, false) { LoadFails = true, Tasks = { ["digest"] = "builtin" } };
        var fetch = new ModelFetch();
        await ModelCheck.Resume(fetch, fake.Source);
        Assert.Equal(ModelFetchState.Failed, fetch.State);
        Assert.Contains("no memory", fetch.Failure);
        // Once the first run is over the failure is still reported.
        var done = FirstRunFlow.Open("Done", "Local", "a1", SettingsState.Ready, _ => { });
        Assert.Equal(ModelFetchState.Failed, await ModelCheck.Run(fetch, done, fake.Source));
    }
}
