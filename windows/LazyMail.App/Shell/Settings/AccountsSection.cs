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
        var accounts = await Host.Read(c => c.Accounts());
        into.Children.Add(Heading("AccountsMail"));
        if (accounts.Length == 0) into.Children.Add(Note(Strings.Get("AccountsNone")));
        foreach (var account in accounts) into.Children.Add(AccountCard(account));
        into.Children.Add(Act("AccountsAdd", AddAccount, primary: true));

        into.Children.Add(Heading("AccountsAlazy"));
        into.Children.Add(await AlazyAccount());
    }

    UIElement AccountCard(AccountInfo account)
    {
        var rows = new List<UIElement>();
        var detail = ProviderName(account.Provider);
        if (account.IsSyncAccount) detail += " - " + Strings.Get("AccountsSyncAccount");
        rows.Add(Caption(detail));
        if (account.Status is AccountStatus.NeedsSignIn needs)
        {
            var problem = Line(string.Format(Strings.Get("AccountsNeedsSignIn"), needs.Reason));
            problem.Foreground = CriticalBrush;
            rows.Add(problem);
        }

        var buttons = Row();
        if (account.Status is AccountStatus.NeedsSignIn)
            buttons.Children.Add(Act("AccountsSignInAgain", () => SignInAgain(account), name: Name("AccountsSignInAgain", account), primary: true));
        if (UsesPassword(account))
            buttons.Children.Add(Act("AccountsChangePassword", () => ChangePassword(account), name: Name("AccountsChangePassword", account)));
        if (!account.IsSyncAccount && account.Mail != MailAccessKind.Local)
            buttons.Children.Add(Act("AccountsMakeSync", () => MakeSync(account), name: Name("AccountsMakeSync", account)));
        buttons.Children.Add(Act("AccountsRemove", () => Remove(account), name: Name("AccountsRemove", account)));
        rows.Add(buttons);
        return Card(account.Address, [.. rows]);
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
        await Report(await Save(c => c.SetSyncAccount(account.Id)), account.Address);
        await Rebuild();
    }

    async Task Remove(AccountInfo account)
    {
        if (!await Ask("AccountsRemoveTitle", string.Format(Strings.Get("AccountsRemoveAsk"), account.Address), "AccountsRemove")) return;
        var moved = await Save(c => c.RemoveAccount(account.Id));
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
        var status = new TextBlock { TextWrapping = TextWrapping.Wrap, Foreground = CriticalBrush };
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
                added = await Save(c =>
                {
                    var result = c.AddAccount(setup);
                    Host.Alerts.Quiet(result.Account.Id);
                    return result;
                });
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
        await Show(dialog);
        // The recovery code goes up only now, once this dialog has gone: WinUI refuses a second one.
        if (added is not null)
        {
            await Host.Notify.Add(added.Account.Address, before);
            await Report(added.Settings);
        }
        await Rebuild();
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
            var amount = $"{left / 1_000_000.0:F2}";
            panel.Children.Add(Line(allowance.ResetsAt is { } at
                ? string.Format(Strings.Get("AlazyAllowanceLeft"), amount, DateTimeOffset.FromUnixTimeSeconds((long)at).LocalDateTime.ToString("d"))
                : string.Format(Strings.Get("AiAllowanceLeft"), amount)));
        }
        else
        {
            panel.Children.Add(Line(Strings.Get("AlazyPlan")));
        }
        return panel;
    }
}
