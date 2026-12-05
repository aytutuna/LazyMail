using uniffi.lazymail_core;
using CoreView = uniffi.lazymail_core.MailView;

namespace LazyMail.Tests;

public class FolderPaneTests
{
    static AccountInfo Account(string id, string address, ProviderKind provider = ProviderKind.Other) =>
        new(id, address, "", provider, MailAccessKind.Imap, new AccountStatus.SignedIn(), false);

    static ViewInfo Inbox(uint unread = 0) => new(new CoreView.Inbox(), "Inbox", "inbox", unread, 10, null);

    static ViewInfo Folder(long id, string name, string? role = null, uint unread = 0, string? delimiter = null) => new(new CoreView.Folder(id), name, role, unread, 5, delimiter);

    static ViewInfo Label(string label, string name, string? role = null) => new(new CoreView.Label(label), name, role, 0, 3, "/");

    static string[] Names(PaneLayout layout) => layout.Entries.Select(e => e.Text).ToArray();

    [Fact]
    public void OneAccountListsItsMailboxesThenItsOwnFolders()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(4), Folder(1, "Sent", "sent"), Folder(2, "Trash", "trash"), Folder(3, "Clients"), Folder(4, "Clients/Acme")])]);
        Assert.Equal(["Inbox", "Sent", "Trash", "Folders and labels", "Clients", "Acme"], Names(layout));
        Assert.Equal(4u, layout.Entries[0].Unread);
        Assert.Equal(Place.OfRole("inbox"), layout.Entries[0].Place);
        var acme = layout.Entries[^1];
        Assert.Equal(1, acme.Depth);
        Assert.Equal("Clients/Acme", acme.Name);
        Assert.Equal(new Place("", "a", new CoreView.Folder(4)), acme.Place);
    }

    [Fact]
    public void AFolderNestsByTheDelimiterOfItsServer()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(), Folder(3, "INBOX.Clients", delimiter: "."), Folder(4, "INBOX.Clients.Acme", delimiter: "."), Folder(5, "Notes/2024", delimiter: ".")])]);
        var acme = layout.Entries.Single(e => e.Name == "INBOX.Clients.Acme");
        Assert.Equal((2, "Acme"), (acme.Depth, acme.Text));
        var slash = layout.Entries.Single(e => e.Name == "Notes/2024");
        Assert.Equal((0, "Notes/2024"), (slash.Depth, slash.Text));
    }

    [Fact]
    public void ATypedSlashBecomesTheServersDelimiter()
    {
        Assert.Equal("Clients.Acme", FolderPane.ForServer("Clients/Acme", [Inbox(), Folder(1, "Clients", delimiter: ".")]));
        Assert.Equal("Clients/Acme", FolderPane.ForServer("Clients/Acme", [Inbox(), Label("x", "x")]));
        Assert.Equal("Clients/Acme", FolderPane.ForServer("Clients/Acme", []));
    }

    [Fact]
    public void DeletingAFolderSaysWhatTheServerHolds()
    {
        var clients = Folder(3, "Clients");
        Assert.Equal("Clients holds 15 messages and 2 folders inside it. Deleting it deletes them all.", FolderPane.DeleteBody("Clients", clients, new FolderHolds(15, 2)));
        Assert.Equal("Clients holds 1 message and 1 folder inside it. Deleting it deletes them all.", FolderPane.DeleteBody("Clients", clients, new FolderHolds(1, 1)));
        Assert.Equal("Clients holds 5 messages. Deleting it deletes them too.", FolderPane.DeleteBody("Clients", clients, new FolderHolds(5, 0)));
        Assert.Equal("Clients holds 1 message. Deleting it deletes them too.", FolderPane.DeleteBody("Clients", clients, new FolderHolds(1, 0)));
        Assert.Equal("Receipts is on 3 messages. Deleting it takes the label off them; the mail stays.", FolderPane.DeleteBody("Receipts", Label("Receipts", "Receipts"), new FolderHolds(3, 0)));
    }

    [Fact]
    public void FoldersFollowTheirParentWhateverTheirNamesSortLike()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(), Folder(1, "Work-old"), Folder(2, "Work/Acme"), Folder(3, "Work stuff"), Folder(4, "Work")])]);
        Assert.Equal(["Work", "Acme", "Work stuff", "Work-old"], Names(layout).Skip(2));
        Assert.Equal([0, 1, 0, 0], layout.Entries.Skip(2).Select(e => e.Depth));
    }

    [Fact]
    public void ARoleNoAccountHoldsIsLeftOut()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox()])]);
        Assert.Equal(["Inbox"], Names(layout));
    }

    [Fact]
    public void GmailArchivesIntoAllMail()
    {
        var gmail = Account("g", "me@gmail.test", ProviderKind.Gmail);
        var layout = FolderPane.Build([(gmail, [Inbox(2), Label("\\Sent", "Sent", "sent"), Folder(7, "All Mail", "all"), Folder(8, "Trash", "trash"), Label("Receipts", "Receipts")])]);
        Assert.Equal("all", layout.ArchiveRole);
        Assert.Equal(["Inbox", "Sent", "All Mail", "Trash", "Folders and labels", "Receipts"], Names(layout));
        Assert.Equal(Place.OfRole("all"), layout.Entries[2].Place);
    }

    [Fact]
    public void AnArchiveFolderBeatsAllMail()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(), Folder(1, "Archive", "archive"), Folder(2, "All Mail", "all")])]);
        Assert.Equal("archive", layout.ArchiveRole);
        Assert.Equal(["Inbox", "Archive", "Folders and labels", "All Mail"], Names(layout));
    }

    [Fact]
    public void SeveralAccountsAddTheirUnreadCountsAndListEachOne()
    {
        var one = Account("a", "one@x.test");
        var two = Account("b", "two@x.test");
        var layout = FolderPane.Build([(one, [Inbox(3), Folder(1, "Sent", "sent")]), (two, [Inbox(4), Folder(5, "Work")])]);
        Assert.Equal(["All accounts", "Inbox", "Sent", "one@x.test", "Inbox", "Sent", "two@x.test", "Inbox", "Work"], Names(layout));
        Assert.Equal(7u, layout.Entries[1].Unread);
        Assert.True(layout.Entries[0].IsHeader);
        // The same name in two places is told apart by the account.
        Assert.Equal("Inbox", layout.Entries[1].ToString().Split(',')[0]);
        Assert.Equal("Inbox (two@x.test), 4 unread", layout.Entries[7].ToString());
        Assert.Equal(new Place("inbox", "b", new CoreView.Inbox()), layout.Entries[7].Place);
    }

    [Fact]
    public void TheTitleFollowsThePlace()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(), Folder(3, "Clients")])]);
        Assert.Equal("Clients", layout.TitleOf(new Place("", "a", new CoreView.Folder(3))));
        Assert.Equal("Search: invoice", layout.TitleOf(Place.Hits("invoice")));
    }

    [Fact]
    public void AlazysSettingsFolderAndLabelAreNotListed()
    {
        var layout = FolderPane.Build([(Account("a", "me@x.test"), [Inbox(), Folder(3, "Clients"), Folder(9, "Alazy"), Label("Alazy", "Alazy")])]);
        Assert.Equal(["Inbox", "Folders and labels", "Clients"], Names(layout));
    }

    [Fact]
    public void OnlyTheOwnFoldersAndLabelsCanBeChanged()
    {
        Assert.True(FolderPane.IsEditable(Folder(1, "Clients")));
        Assert.False(FolderPane.IsEditable(Folder(2, "Trash", "trash")));
        Assert.False(FolderPane.IsEditable(Inbox()));
        Assert.True(FolderPane.IsEditable(Label("Receipts", "Receipts")));
        Assert.False(FolderPane.IsEditable(Label("\\Starred", "Starred")));
        Assert.False(FolderPane.IsEditable(Folder(9, "Alazy")));
        Assert.False(FolderPane.IsEditable(Label("Alazy", "alazy")));
    }

    [Fact]
    public void ASearchIsNotAViewAndABinHoldsDeletedMail()
    {
        Assert.True(Place.Hits("a").IsSearch);
        Assert.False(Place.OfRole("inbox").IsSearch);
        Assert.True(Place.OfRole("trash").Bin);
        Assert.True(new Place("junk", "a", new CoreView.Folder(9)).Bin);
        Assert.False(new Place("", "a", new CoreView.Folder(9)).Bin);
    }
}
