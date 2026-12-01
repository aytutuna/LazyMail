using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using uniffi.lazymail_core;

namespace LazyMail;

sealed class DevicesSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsDevices")
{
    protected override bool Wants(CoreEvent e) =>
        e is CoreEvent.SettingsChanged or CoreEvent.JoinRequested or CoreEvent.NeedsRejoin or CoreEvent.KeyConflict
            or CoreEvent.KeyReplaced or CoreEvent.LeaseChanged;

    protected override async Task Fill(StackPanel into)
    {
        var state = await Host.Read(c => c.SettingsState());
        var view = DevicesView.For(state);
        var message = Note(Strings.Get(view.Message));
        AutomationProperties.SetAutomationId(message, "DevicesState");
        into.Children.Add(message);

        if (view.CanSetUp) into.Children.Add(Act("DevicesSetUp", async () => await Report(await Host.Read(c => c.SetupSettings()))));
        if (view.CanJoin) into.Children.Add(await JoinThisDevice());
        if (view.CanRecover) into.Children.Add(Recover());
        if (view.CanStartNewKey) into.Children.Add(Act("DevicesStartNewKey", StartNewKey));
        if (!view.ListsDevices) return;

        var devices = await Host.Read(c => c.Devices());
        if (view.CanChangeDevices) into.Children.Add(await Requests());
        into.Children.Add(Heading("DevicesList"));
        foreach (var device in devices) into.Children.Add(DeviceCard(device, devices, view.CanChangeDevices));
        if (!view.CanChangeDevices) return;

        into.Children.Add(Heading("DevicesMain"));
        into.Children.Add(await MainComputer(devices));
        into.Children.Add(Heading("DevicesRecovery"));
        into.Children.Add(Note(Strings.Get("DevicesRecoveryBody")));
        into.Children.Add(Act("DevicesNewRecoveryCode", () => NewRecoveryCode(devices)));
    }

    // A new device asks the others to let it in, then types the code the other one shows.
    async Task<UIElement> JoinThisDevice()
    {
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(Heading("DevicesJoin"));
        panel.Children.Add(Row(
            Act("DevicesAskJoin", async () =>
            {
                await Host.Read(c => c.RequestJoin());
                await Rebuild();
            }),
            Act("DevicesCheckAnswers", async () =>
            {
                await Host.Read(c => c.PullSettings());
                await Rebuild();
            })));
        foreach (var offer in await Host.Read(c => c.JoinOffers()))
        {
            var typed = new TextBox { Header = string.Format(Strings.Get("DevicesTypeCode"), offer.Name), MinWidth = 160 };
            AutomationProperties.SetName(typed, string.Format(Strings.Get("DevicesTypeCode"), offer.Name));
            panel.Children.Add(Line(string.Format(Strings.Get("DevicesShowCode"), offer.Name, offer.Code)));
            panel.Children.Add(typed);
            panel.Children.Add(Act("DevicesJoinFinish", async () =>
            {
                await Host.Read(c => c.FinishJoin(offer.DeviceId, typed.Text.Trim()));
                await Rebuild();
            }));
        }
        return panel;
    }

    UIElement Recover()
    {
        var code = new TextBox { Header = Strings.Get("DevicesRecoveryCode"), MinWidth = 320 };
        AutomationProperties.SetName(code, Strings.Get("DevicesRecoveryCode"));
        return new StackPanel
        {
            Spacing = 8,
            Children =
            {
                Heading("DevicesRecover"),
                code,
                Act("DevicesRecoverButton", async () =>
                {
                    var typed = code.Text.Trim();
                    await Host.Read(c => c.Recover(typed));
                    await Rebuild();
                }),
            },
        };
    }

    // The warning names what the other devices lose, before anything is changed.
    async Task StartNewKey()
    {
        var warning = await Host.Read(c => c.NewKeyWarning());
        var names = warning.Devices.Length == 0 ? Strings.Get("DevicesNoOthers") : string.Join(", ", warning.Devices);
        var text = string.Format(Strings.Get("DevicesNewKeyAsk"), names, warning.Changes);
        if (!await Ask("DevicesStartNewKey", text, "DevicesStartNewKey")) return;
        await ShowRecoveryCode(await Host.Read(c => c.StartNewKey()));
        await Rebuild();
    }

    async Task<UIElement> Requests()
    {
        var panel = new StackPanel { Spacing = 8 };
        var requests = await Host.Read(c => c.JoinRequests());
        if (requests.Length == 0) return panel;
        panel.Children.Add(Heading("DevicesRequests"));
        foreach (var request in requests)
        {
            panel.Children.Add(Line(string.Format(Strings.Get("DevicesRequest"), request.Name)));
            if (request.LookAlike) panel.Children.Add(Warning(Strings.Get("DevicesLookAlikeRequest")));
            panel.Children.Add(Row(
                Act("DevicesAllow", () => Allow(request), name: string.Format(Strings.Get("DevicesAllowNamed"), request.Name)),
                Act("DevicesDeny", async () =>
                {
                    await Host.Read(c => c.DenyJoin(request.Nonce));
                    await Rebuild();
                }, name: string.Format(Strings.Get("DevicesDenyNamed"), request.Name))));
        }
        return panel;
    }

    // Both screens show a 4-digit code and each is typed on the other.
    async Task Allow(JoinRequest request)
    {
        await Host.Read(c => c.OfferJoin(request.Nonce));
        var mine = await Host.Read(c => c.JoinCode(request.Nonce));
        var typed = new TextBox { Header = string.Format(Strings.Get("DevicesTypeCode"), request.Name), MinWidth = 160 };
        AutomationProperties.SetName(typed, string.Format(Strings.Get("DevicesTypeCode"), request.Name));
        var content = new StackPanel
        {
            Spacing = 8,
            Children = { Line(string.Format(Strings.Get("DevicesReadOut"), request.Name, mine)), typed },
        };
        if (!await Dialog(Strings.Get("DevicesAllowTitle"), content, "DevicesAllow", "Cancel")) return;
        var entered = typed.Text.Trim();
        await Host.Read(c => c.ApproveJoin(request.Nonce, entered));
        await Rebuild();
    }

    UIElement DeviceCard(DeviceInfo device, DeviceInfo[] all, bool canChange)
    {
        var card = new StackPanel { Spacing = 4, Padding = new Thickness(0, 4, 0, 8) };
        var title = device.Name;
        if (device.IsThisDevice) title += " (" + Strings.Get("DevicesThisDevice") + ")";
        if (device.IsMainComputer) title += " - " + Strings.Get("DevicesMainComputer");
        card.Children.Add(new TextBlock { Text = title, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        if (device.Address is not null) card.Children.Add(Note(device.Address));
        if (device.LookAlike) card.Children.Add(Warning(Strings.Get("DevicesLookAlike")));
        if (!device.HasRecord) card.Children.Add(Warning(Strings.Get("DevicesNoRecord")));
        if (canChange && !device.IsThisDevice)
            card.Children.Add(Act("DevicesRemove", () => RemoveDevice(device, all), name: string.Format(Strings.Get("DevicesRemoveNamed"), device.Name)));
        return card;
    }

    static TextBlock Warning(string text) => new()
    {
        Text = text,
        TextWrapping = TextWrapping.Wrap,
        Foreground = new SolidColorBrush(Microsoft.UI.Colors.DarkOrange),
    };

    // Everyone the person agrees should stay: devices with a record, apart from the one going.
    static string[] Keep(DeviceInfo[] all, string? removed) =>
        all.Where(d => d.HasRecord && d.Id != removed).Select(d => d.Id).ToArray();

    static string Losing(DeviceInfo[] all, string? removed) =>
        string.Join(", ", all.Where(d => !d.HasRecord && d.Id != removed).Select(d => d.Name));

    async Task RemoveDevice(DeviceInfo device, DeviceInfo[] all)
    {
        var text = string.Format(Strings.Get("DevicesRemoveAsk"), device.Name);
        var losing = Losing(all, device.Id);
        if (losing.Length > 0) text += "\n\n" + string.Format(Strings.Get("DevicesRemoveLoses"), losing);
        if (!await Ask("DevicesRemove", text, "DevicesRemove")) return;
        var keep = Keep(all, device.Id);
        var code = await Host.Read(c => c.RemoveDevice(device.Id, keep));
        await ShowRecoveryCode(code);
        await ShowSignOutLinks();
        await Rebuild();
    }

    async Task NewRecoveryCode(DeviceInfo[] all)
    {
        var text = Strings.Get("DevicesNewRecoveryAsk");
        var losing = Losing(all, null);
        if (losing.Length > 0) text += "\n\n" + string.Format(Strings.Get("DevicesRemoveLoses"), losing);
        if (!await Ask("DevicesNewRecoveryCode", text, "DevicesNewRecoveryCode")) return;
        var keep = Keep(all, null);
        await ShowRecoveryCode(await Host.Read(c => c.ReissueRecovery(keep)));
        await Rebuild();
    }

    // A removed device may still be signed in to the mail accounts; each provider's own page ends that.
    async Task ShowSignOutLinks()
    {
        var accounts = await Host.Read(c => c.Accounts());
        var pages = accounts
            .Select(a => (a.Provider, Page: SecurityPage(a.Provider)))
            .Where(p => p.Page is not null)
            .DistinctBy(p => p.Page)
            .ToList();
        if (pages.Count == 0) return;
        var panel = new StackPanel { Spacing = 4, Children = { Line(Strings.Get("DevicesSignOutBody")) } };
        foreach (var (_, page) in pages)
        {
            var uri = new Uri(page!);
            var link = new HyperlinkButton { Content = uri.IdnHost, Padding = new Thickness(0) };
            AutomationProperties.SetName(link, uri.IdnHost);
            link.Click += async (_, _) => await LinkPrompt.AskAndOpen(Root, uri);
            panel.Children.Add(link);
        }
        await Dialog(Strings.Get("DevicesSignOutTitle"), panel, null, "Close");
    }

    internal static string? SecurityPage(ProviderKind kind) => kind switch
    {
        ProviderKind.Gmail => "https://myaccount.google.com/device-activity",
        ProviderKind.Outlook or ProviderKind.Microsoft365 => "https://account.microsoft.com/security",
        ProviderKind.ICloud => "https://account.apple.com/account/manage",
        ProviderKind.Yahoo or ProviderKind.Aol => "https://login.yahoo.com/account/activity",
        ProviderKind.Fastmail => "https://app.fastmail.com/settings/security/devices",
        _ => null,
    };

    async Task<UIElement> MainComputer(DeviceInfo[] devices)
    {
        var main = await Host.Read(c => c.MainComputer());
        var holder = await Host.Read(c => c.LeaseHolder());
        List<Choice> choices = [new("", Strings.Get("DevicesNoMain")), .. devices.Select(d => new Choice(d.Id, d.Name))];
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(Note(Strings.Get("DevicesMainBody")));
        panel.Children.Add(Pick("DevicesMain", choices, main ?? "", async value =>
        {
            await Host.Read(c => c.SetMainComputer(value.Length == 0 ? null : value));
            await Rebuild();
        }));
        if (holder is not null)
        {
            var name = devices.FirstOrDefault(d => d.Id == holder)?.Name ?? holder;
            panel.Children.Add(Note(string.Format(Strings.Get("DevicesLeaseHolder"), name)));
        }
        return panel;
    }
}
