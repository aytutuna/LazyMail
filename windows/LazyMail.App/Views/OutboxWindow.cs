using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;
using Windows.Graphics;

namespace LazyMail;

// What waits to be sent, from every account: a message that failed can be tried again or taken out.
sealed class OutboxWindow : Window
{
    static OutboxWindow? open;

    readonly CoreHost host;
    readonly StackPanel list = new() { Spacing = 8, Padding = new Thickness(16) };
    readonly TextBlock empty = new() { Text = Strings.Get("OutboxEmpty"), Style = (Style)Application.Current.Resources["AlazyBody"] };
    bool refreshing;
    bool again;

    OutboxWindow(CoreHost host, LocalSettings settings)
    {
        this.host = host;
        Title = Strings.Get("OutboxTitle");
        AppWindow.Resize(new SizeInt32(720, 520));
        AutomationProperties.SetAutomationId(list, "OutboxList");
        AutomationProperties.SetName(list, Strings.Get("OutboxTitle"));
        AutomationProperties.SetAutomationId(empty, "OutboxEmpty");
        Content = new Border
        {
            Style = (Style)Application.Current.Resources["AlazySurface"],
            Child = new ScrollViewer { Content = new StackPanel { Children = { empty, list } } },
        };
        Appearance.Register(this, settings);
        host.Event += OnEvent;
        Closed += (_, _) =>
        {
            host.Event -= OnEvent;
            open = null;
        };
        Activated += async (_, _) => await Refresh();
    }

    public static void Show(CoreHost host, LocalSettings settings)
    {
        open ??= new OutboxWindow(host, settings);
        open.Activate();
    }

    void OnEvent(CoreEvent e)
    {
        if (e is CoreEvent.OutboxRan) _ = Refresh();
    }

    // A refresh asked for while one is running is made once more when it ends, so it never shows stale rows.
    async Task Refresh()
    {
        if (refreshing)
        {
            again = true;
            return;
        }
        refreshing = true;
        try
        {
            do
            {
                again = false;
                var rows = await host.Read(core => core.Accounts().SelectMany(a => core.Outbox(a.Id).Select(o => (Account: a.Id, Entry: o))).ToList());
                list.Children.Clear();
                foreach (var (account, entry) in rows) list.Children.Add(Row(account, entry));
                empty.Visibility = rows.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            } while (again);
        }
        catch (CoreException)
        {
            // The next event or the next time the window is activated shows it.
        }
        finally
        {
            refreshing = false;
        }
    }

    UIElement Row(string account, OutboxEntry entry)
    {
        var status = Strings.Get("OutboxStatus" + entry.Status);
        var subject = entry.Subject.Length > 0 ? entry.Subject : Strings.Get("OutboxNoSubject");
        var text = new StackPanel { Spacing = 2 };
        text.Children.Add(new TextBlock { Text = subject, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis });
        text.Children.Add(new TextBlock { Text = string.Format(Strings.Get("OutboxTo"), string.Join(", ", entry.To)), Style = (Style)Application.Current.Resources["AlazyCaption"], TextTrimming = TextTrimming.CharacterEllipsis });
        text.Children.Add(new TextBlock
        {
            Text = entry.LastError is { Length: > 0 } error ? $"{status}: {error}" : status,
            Style = (Style)Application.Current.Resources["AlazyCaption"],
            TextWrapping = TextWrapping.Wrap,
        });

        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
        if (entry.Status == OutboxStatus.Failed) buttons.Children.Add(Command("OutboxRetry", subject, async () => await host.Write(account, core => core.RetryOutboxItem(account, entry.Id))));
        if (entry.Status != OutboxStatus.Sending) buttons.Children.Add(Command("OutboxRemove", subject, async () =>
        {
            if (await ConfirmRemove()) await host.Write(account, core => core.RemoveOutboxItem(account, entry.Id));
        }));

        var grid = new Grid { ColumnSpacing = 12 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.Children.Add(text);
        Grid.SetColumn(buttons, 1);
        grid.Children.Add(buttons);
        var card = new Border { Style = (Style)Application.Current.Resources["AlazyCard"], Child = grid };
        AutomationProperties.SetName(card, $"{subject}, {status}");
        AutomationProperties.SetAutomationId(card, "OutboxRow");
        return card;
    }

    // The Outbox holds the only copy of what was written, so removing it is asked first.
    async Task<bool> ConfirmRemove()
    {
        var dialog = new ContentDialog
        {
            XamlRoot = Content.XamlRoot,
            Title = Strings.Get("OutboxRemoveTitle"),
            Content = new TextBlock { Text = Strings.Get("OutboxRemoveBody"), TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = Strings.Get("OutboxRemove"),
            CloseButtonText = Strings.Get("Cancel"),
            DefaultButton = ContentDialogButton.Close,
        };
        AutomationProperties.SetAutomationId(dialog, "OutboxRemoveAsk");
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    Button Command(string key, string subject, Func<Task> run)
    {
        var button = new Button { Content = Strings.Get(key), Style = (Style)Application.Current.Resources["AlazyQuietButton"] };
        AutomationProperties.SetName(button, $"{Strings.Get(key)} {subject}");
        AutomationProperties.SetAutomationId(button, key);
        button.Click += async (_, _) =>
        {
            button.IsEnabled = false;
            try
            {
                await run();
            }
            catch (CoreException)
            {
                // A message that started sending meanwhile cannot be removed; the refresh shows where it is.
            }
            await Refresh();
        };
        return button;
    }
}
