using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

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

    [DllImport("user32.dll")]
    static extern uint GetDpiForWindow(nint window);

    readonly OneShotTimer statusClear = new();

    public ThreadWindow(CoreHost host, MailRow row, string role, Func<MailRow, string, IReadOnlyList<uniffi.lazymail_core.MessageSummary>, Task> seen)
    {
        Title = row.Subject.Length > 0 ? row.Subject : Strings.Get("AppName");
        var view = new ThreadView(host, this);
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
        var status = new TextBlock { Style = (Style)Application.Current.Resources["AlazyCaption"], Margin = new Thickness(18, 6, 12, 6), TextTrimming = TextTrimming.CharacterEllipsis };
        AutomationProperties.SetAutomationId(status, "Status");
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        view.Status += text =>
        {
            status.Text = text;
            statusClear.Start(TimeSpan.FromSeconds(10), () => status.Text = "");
        };
        var layout = new Grid
        {
            Background = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["AlazyPane"],
            RowDefinitions = { new RowDefinition(), new RowDefinition { Height = GridLength.Auto } },
            Children = { view, status },
        };
        Grid.SetRow(status, 1);
        Content = layout;
        // The web views are closed with the window, not left to the garbage collector.
        open.Add(this);
        Closed += (_, _) =>
        {
            open.Remove(this);
            statusClear.Stop();
            view.Clear();
        };
        var scale = GetDpiForWindow(WinRT.Interop.WindowNative.GetWindowHandle(this)) / 96.0;
        AppWindow.Resize(new Windows.Graphics.SizeInt32((int)(900 * scale), (int)(700 * scale)));
        Activate();
        _ = view.Open(row, role);
    }
}
