using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using uniffi.lazymail_core;
using static LazyMail.PageParts;

namespace LazyMail;

// The person's own actions, the organizer's runs and what rules did, in one list for 30 days
// (section 10). Each line puts back what it describes, as far as that still can be.
public sealed partial class UndoPage : Page
{
    // The list can run to thousands of lines (a rule writes one per message and action), so the
    // page draws the newest ones and the rest come on request.
    const int PageRows = 100;

    CoreHost host = null!;
    string accountId = "";
    int shown = PageRows;
    readonly Dictionary<long, string> subjects = new();
    bool filling;
    bool busy;

    public UndoPage() => InitializeComponent();

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        host = ((PageArgs)e.Parameter).Host;
        await Guard(async () =>
        {
            var accounts = await host.Read(core => core.Accounts());
            if (accounts.Length == 0) return;
            filling = true;
            foreach (var account in accounts)
                AccountPicker.Items.Add(new ComboBoxItem { Content = account.Address, Tag = account.Id });
            AccountPicker.SelectedIndex = 0;
            filling = false;
            AccountPicker.Visibility = accounts.Length > 1 ? Visibility.Visible : Visibility.Collapsed;
            accountId = accounts[0].Id;
            await Refresh();
        });
    }

    async void OnAccountChanged(object sender, SelectionChangedEventArgs e)
    {
        if (filling || AccountPicker.SelectedItem is not ComboBoxItem { Tag: string id }) return;
        accountId = id;
        shown = PageRows;
        subjects.Clear();
        Status.Text = "";
        await Guard(Refresh);
    }

    async Task Guard(Func<Task> work)
    {
        try
        {
            Problem.IsOpen = false;
            await work();
        }
        catch (Exception e)
        {
            Problem.Message = EngineNotice.ProblemKey(e) is { } key ? Strings.Get(key) : e.Message;
            Problem.IsOpen = true;
        }
    }

    async Task Refresh()
    {
        var id = accountId;
        var (own, runs, rules) = await host.Read(core => (
            core.ActionUndoRows(id),
            OrganizeFlow.UndoRuns(core.OrganizeUndoBatches(id)),
            core.RulesUndoRows(id)));
        var items = UndoList.Merge(own, runs, rules);
        var visible = items.Take(shown).ToList();
        await Subjects(visible.Where(i => i.Source != UndoSource.Organizer));
        Rows.Children.Clear();
        foreach (var item in visible)
        {
            var line = item;
            subjects.TryGetValue(line.MessageId, out var subject);
            Rows.Children.Add(Row(
                Text(Describe(line, subject)),
                Small(Strings.Get("UndoRowButton"), string.Format(Strings.Get("UndoRowButtonName"), PageParts.When(line.Created)), () => Put(line), "Undo" + line.Source)));
        }
        Empty.Visibility = items.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        More.Visibility = items.Count > shown ? Visibility.Visible : Visibility.Collapsed;
    }

    async void OnShowMore(object sender, RoutedEventArgs e)
    {
        shown += PageRows;
        await Guard(Refresh);
    }

    // The mail may be gone by now, and the line is then shown without its subject.
    async Task Subjects(IEnumerable<UndoItem> items)
    {
        var id = accountId;
        var wanted = items.Select(i => i.MessageId).Where(m => m != 0 && !subjects.ContainsKey(m)).Distinct().ToList();
        if (wanted.Count == 0) return;
        var found = await host.Read(core =>
        {
            var found = new Dictionary<long, string>();
            foreach (var message in wanted)
            {
                try
                {
                    found[message] = core.Message(id, message).Summary.Subject;
                }
                catch (CoreException)
                {
                    found[message] = "";
                }
            }
            return found;
        });
        foreach (var (message, subject) in found) subjects[message] = subject;
    }

    static string Describe(UndoItem item, string? subject)
    {
        var when = PageParts.When(item.Created);
        var what = item.Source switch
        {
            UndoSource.Organizer => string.Format(Strings.Get(item.Key), Count("Moves", item.Moves), Count("Labels", item.Labels)),
            UndoSource.Own when item.Moves > 0 => string.Format(Strings.Get(item.Key), Count("Messages", item.Moves)),
            _ => Strings.Get(item.Key),
        };
        return subject is null || subject == ""
            ? string.Format(Strings.Get("UndoLine"), what, when)
            : string.Format(Strings.Get("UndoLineOf"), what, subject, when);
    }

    async Task Put(UndoItem item)
    {
        if (busy) return;
        busy = true;
        Scroller.IsEnabled = false;
        try
        {
            await Guard(async () =>
            {
                var id = accountId;
                Status.Text = item.Source switch
                {
                    UndoSource.Own => Outcome(await host.Write(id, core => core.ActionUndo(id, item.Id))),
                    UndoSource.Rule => Outcome(await host.Write(id, core => core.RulesUndo(id, item.Id))),
                    _ => Outcome(await host.Write(id, core => core.OrganizeUndoAll(id, item.Id))),
                };
                await Refresh();
            });
        }
        finally
        {
            busy = false;
            Scroller.IsEnabled = true;
        }
    }

    static string Outcome(UndoResult result) => result switch
    {
        UndoResult.Skipped s => string.Format(Strings.Get("UndoSkipped"), s.Reason),
        _ => Strings.Get("UndoRestored"),
    };

    static string Outcome(OrganizeUndoReport report) =>
        string.Format(Strings.Get("UndoOrganizerDone"), report.Restored, report.Skipped.Length);
}
