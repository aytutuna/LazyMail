using Microsoft.UI.Xaml;

namespace LazyMail;

// A conversation in a window of its own, opened with a double click on its line.
sealed class ThreadWindow : Window
{
    public ThreadWindow(CoreHost host, LocalSettings settings, MailRow row, Func<string, uniffi.lazymail_core.MessageSummary, Task> seen)
    {
        Title = row.Subject.Length > 0 ? row.Subject : Strings.Get("AppName");
        var view = new ThreadView(host, settings, this);
        view.LinkRequested += async link =>
        {
            if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(view.XamlRoot, link.Uri!);
        };
        view.Seen += async (account, message) =>
        {
            try
            {
                await seen(account, message);
            }
            catch (Exception)
            {
                // The list shows the message as unread until the next sync; there is nothing to tell the person here.
            }
        };
        Content = new Microsoft.UI.Xaml.Controls.Grid { Background = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["AlazyPane"], Children = { view } };
        // The web views are closed with the window, not left to the garbage collector.
        Closed += (_, _) => view.Clear();
        AppWindow.Resize(new Windows.Graphics.SizeInt32(900, 700));
        Activate();
        _ = view.Open(row);
    }
}
