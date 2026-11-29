using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

public sealed partial class InboxPage : Page
{
    readonly MailWebView mail = new();

    public InboxPage()
    {
        InitializeComponent();
        MailHost.Children.Add(mail);
        mail.LinkRequested += OnLink;
    }

    async void OnLoaded(object sender, RoutedEventArgs e)
    {
        await mail.Start(Path.Combine(AppContext.BaseDirectory, "web"));
        mail.Show(RequestPolicy.ViewerPage, []);
    }

    async void OnLink(LinkDecision link)
    {
        if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(XamlRoot, link.Uri!);
        // TODO: LinkKind.Compose opens a new message once compose exists.
    }
}
