using uniffi.lazymail_core;

namespace LazyMail;

// Adding the first account in two steps: the provider is found from the address, then the
// account is added with the app password the provider needs.
sealed class NewAccount(CoreHost host)
{
    public Discovered? Found { get; private set; }

    public AppPasswordHelp? Help { get; private set; }

    // Microsoft accounts sign in through Microsoft, not with a password.
    public bool NeedsPassword => Found is { Provider: not (ProviderKind.Outlook or ProviderKind.Microsoft365) };

    // False when the settings could not be found and the person would have to type them.
    public async Task<bool> Discover(string address)
    {
        Found = await host.Read(c => c.Discover(address));
        if (Found is null) return false;
        var provider = Found.Provider;
        Help = await host.Read(c => c.AppPasswordHelp(provider));
        return true;
    }

    // Back to asking for the address, for one that was mistyped and still resolved.
    public void Reset()
    {
        Found = null;
        Help = null;
    }

    // Adds the account the discovery found. The notification default waits on this PC until the
    // settings sync is ready, so nothing is written to the synced settings here.
    public async Task<AddedAccount> Add(string address, string name, string? password)
    {
        var found = Found ?? throw new InvalidOperationException("the address was not looked up");
        var provider = found.Provider;
        var before = (await host.Read(c => c.Accounts())).Length;
        var checkedPassword = NeedsPassword && password is not null ? await host.Read(c => c.CheckAppPassword(provider, password)) : null;
        var setup = new AccountSetup(address, name, provider, checkedPassword,
            provider == ProviderKind.Other ? found.Server : null, null, false);
        var added = await host.Write(CoreHost.SettingsQueue, c => c.AddAccount(setup));
        await host.Notify.Add(added.Account.Address, before);
        return added;
    }
}
