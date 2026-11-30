using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

public sealed partial class InboxPage : Page
{
    readonly MailView mail = new() { Visibility = Visibility.Collapsed };

    public InboxPage()
    {
        InitializeComponent();
        MailHost.Children.Add(mail);
        mail.LinkRequested += OnLink;
    }

    // The page opens with no email selected; the list that selects one comes with the inbox.
    internal async Task ShowMessage(MailContent content)
    {
        NoMessage.Visibility = Visibility.Collapsed;
        mail.Visibility = Visibility.Visible;
        await mail.Show(content);
    }

    async void OnLink(LinkDecision link)
    {
        if (link.Kind == LinkKind.Web) await LinkPrompt.AskAndOpen(XamlRoot, link.Uri!);
        // TODO: LinkKind.Compose opens a new message once compose exists.
    }
}
