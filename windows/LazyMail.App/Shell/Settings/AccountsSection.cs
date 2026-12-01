using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class AccountsSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsAccounts")
{
    protected override bool Wants(CoreEvent e) =>
        e is CoreEvent.NeedsSignIn or CoreEvent.AiSignedOut or CoreEvent.AiAllowance;

    protected override async Task Fill(StackPanel into)
    {
        await WritePendingNotify();
        var accounts = await Host.Read(c => c.Accounts());
        into.Children.Add(Heading("AccountsMail"));
        if (accounts.Length == 0) into.Children.Add(Note(Strings.Get("AccountsNone")));
        foreach (var account in accounts) into.Children.Add(AccountCard(account));
        into.Children.Add(Act("AccountsAdd", AddAccount));

        into.Children.Add(Heading("AccountsAlazy"));
        into.Children.Add(await AlazyAccount());
    }

    UIElement AccountCard(AccountInfo account)
    {
        var card = new StackPanel { Spacing = 4, Padding = new Thickness(0, 4, 0, 8) };
        card.Children.Add(new TextBlock { Text = account.Address, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        var detail = ProviderName(account.Provider);
        if (account.IsSyncAccount) detail += " - " + Strings.Get("AccountsSyncAccount");
        card.Children.Add(Note(detail));
        if (account.Status is AccountStatus.NeedsSignIn needs)
        {
            card.Children.Add(new TextBlock
            {
                Text = string.Format(Strings.Get("AccountsNeedsSignIn"), needs.Reason),
                TextWrapping = TextWrapping.Wrap,
                Foreground = new SolidColorBrush(Microsoft.UI.Colors.IndianRed),
            });
        }

        var buttons = Row();
        if (account.Status is AccountStatus.NeedsSignIn)
            buttons.Children.Add(Act("AccountsSignInAgain", () => SignInAgain(account), name: Name("AccountsSignInAgain", account)));
        if (UsesPassword(account))
            buttons.Children.Add(Act("AccountsChangePassword", () => ChangePassword(account), name: Name("AccountsChangePassword", account)));
        if (!account.IsSyncAccount && account.Mail != MailAccessKind.Local)
            buttons.Children.Add(Act("AccountsMakeSync", () => MakeSync(account), name: Name("AccountsMakeSync", account)));
        buttons.Children.Add(Act("AccountsRemove", () => Remove(account), name: Name("AccountsRemove", account)));
        card.Children.Add(buttons);
        return card;
    }

    // Each button names its account, so a screen reader can tell them apart.
    static string Name(string key, AccountInfo account) => Strings.Get(key) + " " + account.Address;

    static bool UsesPassword(AccountInfo account) =>
        account.Mail == MailAccessKind.Imap && account.Provider is not (ProviderKind.Outlook or ProviderKind.Microsoft365 or ProviderKind.Local);

    static string ProviderName(ProviderKind kind) => kind switch
    {
        ProviderKind.Outlook => "Outlook.com",
        ProviderKind.Microsoft365 => "Microsoft 365",
        ProviderKind.ICloud => "iCloud",
        ProviderKind.ProtonBridge => "Proton Mail Bridge",
        ProviderKind.Other => Strings.Get("ProviderOther"),
        ProviderKind.Local => Strings.Get("ProviderLocal"),
        _ => kind.ToString(),
    };

    async Task SignInAgain(AccountInfo account)
    {
        await Host.Write(account.Id, c => c.SignedInAgain(account.Id));
        Host.State.SignedIn(account.Id);
        await Rebuild();
    }

    async Task ChangePassword(AccountInfo account)
    {
        var help = await Host.Read(c => c.AppPasswordHelp(account.Provider));
        var password = new PasswordBox { Header = Strings.Get("AccountsAppPassword"), MinWidth = 300 };
        AutomationProperties.SetName(password, Strings.Get("AccountsAppPassword"));
        var content = new StackPanel { Spacing = 8 };
        if (help is not null) content.Children.Add(HelpSteps(help));
        content.Children.Add(password);
        if (!await Dialog(Strings.Get("AccountsChangePassword"), content, "Save", "Cancel")) return;
        var shown = password.Password;
        var checkedPassword = await Host.Read(c => c.CheckAppPassword(account.Provider, shown));
        await Host.Write(account.Id, c => c.SetAppPassword(account.Id, checkedPassword));
        await SignInAgain(account);
    }

    UIElement HelpSteps(AppPasswordHelp help)
    {
        var panel = new StackPanel { Spacing = 4 };
        for (var i = 0; i < help.Steps.Length; i++) panel.Children.Add(Line($"{i + 1}. {help.Steps[i]}"));
        if (Uri.TryCreate(help.Url, UriKind.Absolute, out var uri))
            panel.Children.Add(InlineLink(uri));
        return panel;
    }

    async Task MakeSync(AccountInfo account)
    {
        if (!await Ask("SettingsTitle", string.Format(Strings.Get("AccountsMakeSyncAsk"), account.Address), "AccountsMakeSync")) return;
        await Report(await Host.Write(account.Id, c => c.SetSyncAccount(account.Id)));
        await Rebuild();
    }

    async Task Remove(AccountInfo account)
    {
        if (!await Ask("AccountsRemoveTitle", string.Format(Strings.Get("AccountsRemoveAsk"), account.Address), "AccountsRemove")) return;
        var moved = await Host.Write(account.Id, c => c.RemoveAccount(account.Id));
        await Report(moved);
        await Rebuild();
    }

    async Task AddAccount()
    {
        var before = (await Host.Read(c => c.Accounts())).Length;
        var address = new TextBox { Header = Strings.Get("AddAccountAddress"), MinWidth = 320 };
        var name = new TextBox { Header = Strings.Get("AddAccountName"), MinWidth = 320 };
        var password = new PasswordBox { Header = Strings.Get("AccountsAppPassword"), Visibility = Visibility.Collapsed };
        var steps = new StackPanel { Spacing = 4 };
        var status = new TextBlock { TextWrapping = TextWrapping.Wrap, Foreground = new SolidColorBrush(Microsoft.UI.Colors.IndianRed) };
        AutomationProperties.SetName(address, Strings.Get("AddAccountAddress"));
        AutomationProperties.SetName(name, Strings.Get("AddAccountName"));
        AutomationProperties.SetName(password, Strings.Get("AccountsAppPassword"));
        AutomationProperties.SetName(status, Strings.Get("AddAccountStatus"));

        var dialog = new ContentDialog
        {
            XamlRoot = Root,
            RequestedTheme = Appearance.ThemeOf(Root),
            Title = Strings.Get("AccountsAdd"),
            Content = new StackPanel { Spacing = 8, Children = { address, name, steps, password, status } },
            PrimaryButtonText = Strings.Get("AddAccountContinue"),
            CloseButtonText = Strings.Get("Cancel"),
            DefaultButton = ContentDialogButton.Primary,
        };
        Discovered? found = null;
        AddedAccount? added = null;
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            args.Cancel = true;
            var deferral = args.GetDeferral();
            status.Text = "";
            try
            {
                if (found is null)
                {
                    var typed = address.Text.Trim();
                    found = await Host.Read(c => c.Discover(typed));
                    if (found is null)
                    {
                        status.Text = Strings.Get("AddAccountNotFound");
                        return;
                    }
                    address.IsEnabled = false;
                    var provider = found.Provider;
                    var help = await Host.Read(c => c.AppPasswordHelp(provider));
                    if (help is not null) steps.Children.Add(HelpSteps(help));
                    password.Visibility = provider is ProviderKind.Outlook or ProviderKind.Microsoft365 ? Visibility.Collapsed : Visibility.Visible;
                    // Settings that came from DNS are not verified: the person sees the servers before the password goes there.
                    dialog.PrimaryButtonText = Strings.Get(found.NeedsConfirmation ? "AddAccountConfirmAdd" : "AddAccountAdd");
                    if (found.NeedsConfirmation)
                        status.Text = string.Format(Strings.Get("AddAccountConfirmServer"), found.Server.ImapHost, found.Server.SmtpHost);
                    return;
                }
                var chosen = found.Provider;
                var shown = password.Password;
                var checkedPassword = password.Visibility == Visibility.Visible
                    ? await Host.Read(c => c.CheckAppPassword(chosen, shown))
                    : null;
                var setup = new AccountSetup(address.Text.Trim(), name.Text.Trim(), chosen, checkedPassword,
                    chosen == ProviderKind.Other ? found.Server : null, null, false);
                added = await Host.Read(c => c.AddAccount(setup));
                dialog.Hide();
            }
            catch (Exception e)
            {
                status.Text = Say(e);
            }
            finally
            {
                deferral.Complete();
            }
        };
        await dialog.ShowAsync();
        // The recovery code goes up only now, once this dialog has gone: WinUI refuses a second one.
        if (added is not null)
        {
            await Report(added.Settings);
            await SetNotify(added.Account.Address, before);
        }
        await Rebuild();
    }

    // Written here, once, so the value does not depend on where the account sits in the list later.
    // The default is kept on this PC until the settings sync is ready, and only written for a key no device has set.
    async Task SetNotify(string address, int accountsBefore)
    {
        var pending = Ctx.Local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []);
        pending[SyncedKeys.NotifyAccount(address)] = Notify.ForNewAccount(accountsBefore);
        Ctx.Local.Set(LocalKeys.PendingNotify, pending);
        await WritePendingNotify();
    }

    async Task WritePendingNotify()
    {
        var pending = Ctx.Local.Get<Dictionary<string, string>>(LocalKeys.PendingNotify, []);
        if (pending.Count == 0 || await SyncedValues() is not { } synced) return;
        foreach (var (key, value) in Notify.Unset(synced, pending)) await Save(c => c.SetSetting(key, value));
        Ctx.Local.Set(LocalKeys.PendingNotify, new Dictionary<string, string>());
    }

    async Task<UIElement> AlazyAccount()
    {
        var panel = new StackPanel { Spacing = 4 };
        panel.Children.Add(Note(Strings.Get("AlazyAccountBody")));
        if (Host.State.AiSignedOut)
        {
            panel.Children.Add(Line(Strings.Get("AlazySignedOut")));
            return panel;
        }
        var allowance = await Host.Read(c => c.AiHostedAllowance());
        if (allowance is null)
        {
            panel.Children.Add(Line(Strings.Get("AlazyNoUseYet")));
        }
        else if (allowance.RemainingMicrousd is { } left)
        {
            var resets = allowance.ResetsAt is { } at ? DateTimeOffset.FromUnixTimeSeconds((long)at).LocalDateTime.ToString("d") : "";
            panel.Children.Add(Line(string.Format(Strings.Get("AlazyAllowanceLeft"), $"{left / 1_000_000.0:F2}", resets)));
        }
        else
        {
            panel.Children.Add(Line(Strings.Get("AlazyPlan")));
        }
        return panel;
    }
}
