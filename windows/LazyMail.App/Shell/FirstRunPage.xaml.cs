using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;

namespace LazyMail;

// Steps 1 to 3 of the first run take the whole page; once the account is in, the Today page opens.
public sealed partial class FirstRunPage : Page
{
    PageArgs args = null!;

    public FirstRunPage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        args = (PageArgs)e.Parameter;
        Show();
    }

    void Show()
    {
        if (!args.Window.FirstRun.FillsPage)
        {
            args.Window.ShowToday();
            return;
        }
        Step.Child = new FirstRunSection(args.Window.NewSettingsContext(), args.Window.NewFirstRunContext(Show));
    }
}
