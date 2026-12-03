using Microsoft.UI.Xaml;

namespace LazyMail;

// A conversation in a window of its own, opened with a double click on its line.
sealed class ThreadWindow : Window
{
    static readonly List<ThreadWindow> open = [];

    // They talk to the core, so they end with the main window.
    public static void CloseAll()
    {
        foreach (var window in open.ToList()) window.Close();
    }

    public ThreadWindow(CoreHost host, LocalSettings settings, MailRow row, string role, Func<MailRow, string, IReadOnlyList<uniffi.lazymail_core.MessageSummary>, Task> seen)
    {
        Title = row.Subject.Length > 0 ? row.Subject : Strings.Get("AppName");
        var view = new ThreadView(host, settings, this);
        view.LinkRequested += async link =>
        {
            if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(view.XamlRoot, link.Uri!);
        };
        view.Seen += async (shown, shownRole, messages) =>
        {
            try
            {
                await seen(shown, shownRole, messages);
            }
            catch (Exception)
            {
                // The list shows the messages as unread until the next sync; there is nothing to tell the person here.
            }
        };
        Content = new Microsoft.UI.Xaml.Controls.Grid { Background = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["AlazyPane"], Children = { view } };
        // The web views are closed with the window, not left to the garbage collector.
        open.Add(this);
        Closed += (_, _) =>
        {
            open.Remove(this);
            view.Clear();
        };
        AppWindow.Resize(new Windows.Graphics.SizeInt32(900, 700));
        Activate();
        _ = view.Open(row, role);
    }
}
