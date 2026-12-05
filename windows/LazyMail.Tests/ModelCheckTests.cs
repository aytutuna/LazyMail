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
            () =>
            {
                Points++;
                Order.Add("point");
                return Task.CompletedTask;
            },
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
}
