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

    public ThreadWindow(CoreHost host, LocalSettings settings, MailRow row, string role, Func<MailRow, string, IReadOnlyList<uniffi.lazymail_core.MessageSummary>, Task> seen)
    {
        Title = row.Subject.Length > 0 ? row.Subject : Strings.Get("AppName");
        var view = new ThreadView(host, this);
        view.LinkRequested += async link =>
        {
            if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(view.XamlRoot, link.Uri!);
            else if (link.Kind == LinkKind.Compose)
                ComposeWindow.Open(host, settings, ComposeRequest.FromLink(row.AccountId, MailtoLink.Parse(link.Uri!)));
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
        var answers = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, Margin = new Thickness(18, 8, 12, 0) };
        answers.Children.Add(AnswerButton("ThreadReply", "Reply", ComposeRequest.Reply(row.AccountId, row.MessageId)));
        answers.Children.Add(AnswerButton("ThreadReplyAll", "ReplyAll", ComposeRequest.Reply(row.AccountId, row.MessageId, all: true)));
        answers.Children.Add(AnswerButton("ThreadForward", "Forward", ComposeRequest.Forward(row.AccountId, row.MessageId)));
        // Answering is to what the list shows: a draft is opened for writing from the list, not here.
        if (role == "drafts") answers.Visibility = Visibility.Collapsed;
        var layout = new Grid
        {
            Background = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["AlazyPane"],
            RowDefinitions = { new RowDefinition { Height = GridLength.Auto }, new RowDefinition(), new RowDefinition { Height = GridLength.Auto } },
            Children = { answers, view, status },
        };
        Grid.SetRow(view, 1);
        Grid.SetRow(status, 2);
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

        Button AnswerButton(string label, string id, ComposeRequest request)
        {
            var button = new Button { Content = Strings.Get(label), Style = (Style)Application.Current.Resources["AlazyQuietButton"] };
            AutomationProperties.SetAutomationId(button, id);
            button.Click += (_, _) => ComposeWindow.Open(host, settings, request);
            return button;
        }
    }
}
