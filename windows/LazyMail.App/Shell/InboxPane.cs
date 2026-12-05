using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Text;
using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;
using Windows.System;

namespace LazyMail;

// The folders pane, its folder commands, search, the download status and the sign-in banners.
public sealed partial class InboxPage
{
    Dictionary<string, string> addresses = [];

    void PaneChanged() => paneRefresh.Start(TimeSpan.FromMilliseconds(300), async () => await RefreshPane());

    async Task RefreshPane()
    {
        if (!ready) return;
        PaneLayout next;
        try
        {
            var data = await host.Read(c =>
            {
                var found = new List<(AccountInfo, ViewInfo[])>();
                foreach (var account in c.Accounts())
                {
                    try
                    {
                        found.Add((account, c.Views(account.Id)));
                    }
                    catch (CoreException)
                    {
                        // An account that cannot be read adds nothing to the pane.
                    }
                }
                return found;
            });
            addresses = data.ToDictionary(d => d.Item1.Id, d => d.Item1.Address);
            next = FolderPane.Build(data);
        }
        catch (Exception)
        {
            return;
        }
        if (!ready) return;
        if (!next.Entries.SequenceEqual(layout.Entries))
        {
            layout = next;
            paneQuiet = true;
            try
            {
                paneItems.Clear();
                foreach (var entry in next.Entries) paneItems.Add(entry);
            }
            finally
            {
                paneQuiet = false;
            }
        }
        layout = next;
        // A folder that was deleted, here or elsewhere, leaves the list on the Inbox.
        if (!place.IsSearch && place.View is not null && !next.Entries.Any(e => e.Place == place))
        {
            SetPlace(Place.OfRole("inbox"));
            return;
        }
        SelectInPane();
        UpdateTitle();
        UpdateFolderButtons(Pane.SelectedItem as PaneEntry);
    }

    void UpdateFolderButtons(PaneEntry? chosen)
    {
        var editable = chosen is { Editable: true };
        RenameFolderButton.IsEnabled = editable;
        DeleteFolderButton.IsEnabled = editable;
    }

    // Search

    async void OnSearchKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == VirtualKey.Escape)
        {
            e.Handled = true;
            SearchBox.Text = "";
            if (place.IsSearch) SetPlace(Place.OfRole("inbox"));
            List.Focus(FocusState.Keyboard);
        }
        else if (e.Key == VirtualKey.Enter)
        {
            e.Handled = true;
            var text = SearchBox.Text.Trim();
            if (text.Length == 0)
            {
                if (place.IsSearch) SetPlace(Place.OfRole("inbox"));
                return;
            }
            // A search lists messages, whatever the conversations setting says.
            await Search(text);
        }
    }

    async Task Search(string text)
    {
        place = Place.Hits(text);
        source.Place = place;
        source.Single = true;
        paneQuiet = true;
        Pane.SelectedItem = null;
        paneQuiet = false;
        UpdateTitle();
        EmptyTrashButton.Visibility = Visibility.Collapsed;
        ShowNone();
        await Reload();
    }

    // Folder commands

    async void OnNewFolder(object sender, RoutedEventArgs e)
    {
        var accounts = (await host.Read(c => c.Accounts())).ToList();
        if (accounts.Count == 0) return;
        var name = new TextBox { Header = Strings.Get("FolderName"), MinWidth = 320 };
        AutomationProperties.SetAutomationId(name, "FolderName");
        AutomationProperties.SetName(name, Strings.Get("FolderName"));
        var content = new StackPanel { Spacing = 8 };
        ComboBox? which = null;
        if (accounts.Count > 1)
        {
            which = new ComboBox { Header = Strings.Get("FolderAccount"), MinWidth = 320 };
            AutomationProperties.SetAutomationId(which, "FolderAccount");
            AutomationProperties.SetName(which, Strings.Get("FolderAccount"));
            foreach (var a in accounts) which.Items.Add(a.Address);
            which.SelectedIndex = Math.Max(0, accounts.FindIndex(a => a.Id == place.AccountId));
            content.Children.Add(which);
        }
        content.Children.Add(name);
        content.Children.Add(new TextBlock { Text = Strings.Get("FolderNameHint"), Style = (Style)Application.Current.Resources["AlazyCaption"], TextWrapping = TextWrapping.Wrap });
        if (!await Ask(Strings.Get("NewFolderTitle"), content, Strings.Get("FolderCreate"), name)) return;
        var account = accounts[which?.SelectedIndex ?? 0];
        try
        {
            var wanted = FolderPane.ForServer(name.Text.Trim(), await host.Read(c => c.Views(account.Id)));
            var made = await host.Write(account.Id, c => c.CreateFolder(account.Id, wanted));
            await RefreshPane();
            Say(string.Format(Strings.Get("StatusFolderMade"), wanted));
            var madePlace = new Place(made.Role ?? "", account.Id, made.View);
            if (layout.Entries.Any(x => x.Place == madePlace)) SetPlace(madePlace);
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    async void OnRenameFolder(object sender, RoutedEventArgs e)
    {
        if (Pane.SelectedItem is not PaneEntry { Editable: true, View: { } view, Place: { AccountId: { } accountId } entryPlace } entry) return;
        var name = new TextBox { Header = Strings.Get("FolderName"), Text = entry.Name, MinWidth = 320 };
        AutomationProperties.SetAutomationId(name, "FolderName");
        AutomationProperties.SetName(name, Strings.Get("FolderName"));
        var content = new StackPanel { Spacing = 8, Children = { name, new TextBlock { Text = Strings.Get("FolderNameHint"), Style = (Style)Application.Current.Resources["AlazyCaption"], TextWrapping = TextWrapping.Wrap } } };
        if (!await Ask(Strings.Get("RenameFolderTitle"), content, Strings.Get("FolderRename"), name)) return;
        try
        {
            var wanted = FolderPane.ForServer(name.Text.Trim(), await host.Read(c => c.Views(accountId)));
            if (wanted == entry.Name) return;
            await host.Write(accountId, c => c.RenameFolder(accountId, view.View, wanted));
            // A label is known by its name, so the open list follows it there.
            if (place == entryPlace && view.View is CoreView.Label) place = source.Place = entryPlace with { View = new CoreView.Label(wanted) };
            await RefreshPane();
            Say(Strings.Get("StatusFolderRenamed"));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    async void OnDeleteFolder(object sender, RoutedEventArgs e)
    {
        if (Pane.SelectedItem is not PaneEntry { Editable: true, View: { } view, Place: { AccountId: { } accountId } } entry) return;
        var label = view.View is CoreView.Label;
        // A folder with mail in it asks first; one that looks empty here may still hold mail this computer has not seen.
        if (view.Total > 0)
        {
            var body = string.Format(Strings.Get(label ? "DeleteLabelBody" : "DeleteFolderBody"), entry.Name, view.Total);
            if (!await Ask(string.Format(Strings.Get("DeleteFolderTitle"), entry.Text), new TextBlock { Text = body, TextWrapping = TextWrapping.Wrap }, Strings.Get("FolderDelete"))) return;
        }
        try
        {
            try
            {
                await host.Write(accountId, c => c.DeleteFolder(accountId, view.View, view.Total > 0));
            }
            catch (CoreException.Invalid) when (view.Total == 0)
            {
                var body = new TextBlock { Text = string.Format(Strings.Get("DeleteFolderMore"), entry.Name), TextWrapping = TextWrapping.Wrap };
                if (!await Ask(string.Format(Strings.Get("DeleteFolderTitle"), entry.Text), body, Strings.Get("FolderDelete"))) return;
                await host.Write(accountId, c => c.DeleteFolder(accountId, view.View, true));
            }
            await RefreshPane();
            Say(Strings.Get("StatusFolderDeleted"));
        }
        catch (Exception)
        {
            Say(Strings.Get("ActionFailed"));
        }
    }

    // A dialog with this content. When `box` is given the primary button waits for it to hold text.
    async Task<bool> Ask(string title, UIElement content, string action, TextBox? box = null)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = title,
            Content = content,
            PrimaryButtonText = action,
            CloseButtonText = Strings.Get("LinkPromptCancel"),
            DefaultButton = ContentDialogButton.Primary,
        };
        if (box is not null)
        {
            dialog.IsPrimaryButtonEnabled = box.Text.Trim().Length > 0;
            box.TextChanged += (_, _) => dialog.IsPrimaryButtonEnabled = box.Text.Trim().Length > 0;
        }
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    // The first download

    void ShowDownload()
    {
        DownloadBox.Children.Clear();
        DownloadBox.Visibility = download.Active ? Visibility.Visible : Visibility.Collapsed;
        if (!download.Active) return;
        var title = Caption(Strings.Get("DownloadTitle"), "DownloadStatus");
        title.FontWeight = FontWeights.SemiBold;
        DownloadBox.Children.Add(title);
        foreach (var p in download.Folders) DownloadBox.Children.Add(Caption(DownloadStatus.Line(p, CultureInfo.CurrentCulture), "DownloadFolder"));
        foreach (var (account, resume) in download.Limits)
        {
            var who = addresses.GetValueOrDefault(account) ?? account;
            DownloadBox.Children.Add(Caption(string.Format(Strings.Get("DownloadLimited"), who, resume.ToLocalTime().ToString("t", CultureInfo.CurrentCulture)), "DownloadLimited"));
        }
    }

    static TextBlock Caption(string text, string id)
    {
        var block = new TextBlock { Text = text, Style = (Style)Application.Current.Resources["AlazyCaption"], TextWrapping = TextWrapping.Wrap };
        AutomationProperties.SetAutomationId(block, id);
        return block;
    }

    // Accounts that need the person to sign in

    // The accounts the core already reported as needing it when the page opens.
    async Task CheckSignIn()
    {
        try
        {
            var accounts = await host.Read(c => c.Accounts());
            addresses = accounts.ToDictionary(a => a.Id, a => a.Address);
            foreach (var a in accounts)
                if (a.Status is AccountStatus.NeedsSignIn needs && !host.State.NeedsSignIn.ContainsKey(a.Id)) host.State.Apply(new CoreEvent.NeedsSignIn(a.Id, needs.Reason));
            ShowBanners();
        }
        catch (Exception)
        {
            // The banners come with the next event.
        }
    }

    void ShowBanners()
    {
        Banners.Children.Clear();
        foreach (var (accountId, reason) in host.State.NeedsSignIn)
        {
            var who = addresses.GetValueOrDefault(accountId) ?? accountId;
            var message = string.Format(Strings.Get("SignInMessage"), who, reason);
            var bar = new InfoBar
            {
                Severity = InfoBarSeverity.Error,
                IsOpen = true,
                IsClosable = false,
                Title = Strings.Get("SignInTitle"),
                Message = message,
            };
            var button = new Button { Content = Strings.Get("SignInButton") };
            AutomationProperties.SetName(button, string.Format(Strings.Get("SignInButtonFor"), who));
            AutomationProperties.SetAutomationId(button, "SignInButton");
            button.Click += (_, _) => window.OpenSettings("Accounts");
            bar.ActionButton = button;
            AutomationProperties.SetAutomationId(bar, "SignInBanner");
            AutomationProperties.SetName(bar, message);
            Banners.Children.Add(bar);
        }
    }
}
