using uniffi.lazymail_core;

namespace LazyMail.FixtureTests;

public class NewAccountTests : IDisposable
{
    sealed class PlainKey : WrappingKey
    {
        public byte[] Wrap(byte[] aad, byte[] plain) => plain;

        public byte[] Unwrap(byte[] aad, byte[] wrapped) => wrapped;
    }

    sealed class NoTokens : TokenProvider
    {
        public string AccessToken(string accountId, string address, TokenResource resource) => throw new TokenFailure.InteractionRequired();
    }

    readonly string dir = Path.Combine(Path.GetTempPath(), "alazy-fixture-" + Guid.NewGuid());
    readonly CoreHost host;

    public NewAccountTests()
    {
        Directory.CreateDirectory(dir);
        host = CoreHost.Open(dir, new PlainKey(), new NoTokens(), new LocalSettings(Path.Combine(dir, "local.json")), run => run()).GetAwaiter().GetResult();
    }

    public void Dispose()
    {
        host.Dispose();
        Directory.Delete(dir, true);
    }

    [Fact]
    public async Task AKnownProviderIsFoundWithoutTheNetworkAndTheAddressCanBeChosenAgain()
    {
        var account = new NewAccount(host);
        Assert.True(await account.Discover("me@gmail.com"));
        Assert.Equal(ProviderKind.Gmail, account.Found!.Provider);
        Assert.True(account.NeedsPassword);
        Assert.NotNull(account.Help);

        account.Reset();
        Assert.Null(account.Found);
        Assert.Null(account.Help);
        await Assert.ThrowsAsync<InvalidOperationException>(() => account.Add("me@gmail.com", "Me", null));

        Assert.True(await account.Discover("me@outlook.com"));
        Assert.Equal(ProviderKind.Outlook, account.Found!.Provider);
        Assert.False(account.NeedsPassword);
    }
}
