using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Printing;
using Windows.Graphics.Printing;

namespace LazyMail;

// Prints the recovery code through the system print dialog. The page is drawn in memory and handed to
// the print spooler, so the code is never written to a file of ours.
static class RecoveryPrint
{
    public static async Task Show(Window owner, string code)
    {
        var window = WinRT.Interop.WindowNative.GetWindowHandle(owner);
        var manager = PrintManagerInterop.GetForWindow(window);
        var document = new PrintDocument();
        var area = new Windows.Foundation.Size(640, 900);

        document.Paginate += (_, e) =>
        {
            var page = e.PrintTaskOptions.GetPageDescription(1).ImageableRect;
            if (page.Width > 0 && page.Height > 0) area = new Windows.Foundation.Size(page.Width, page.Height);
            document.SetPreviewPageCount(1, PreviewPageCountType.Final);
        };
        document.GetPreviewPage += (_, _) => document.SetPreviewPage(1, Page(code, area));
        document.AddPages += (_, _) =>
        {
            document.AddPage(Page(code, area));
            document.AddPagesComplete();
        };

        void Requested(PrintManager _, PrintTaskRequestedEventArgs e) =>
            e.Request.CreatePrintTask(Strings.Get("RecoveryCodeTitle"), task => task.SetSource(document.DocumentSource));

        manager.PrintTaskRequested += Requested;
        try
        {
            await PrintManagerInterop.ShowPrintUIForWindowAsync(window);
        }
        finally
        {
            manager.PrintTaskRequested -= Requested;
        }
    }

    static UIElement Page(string code, Windows.Foundation.Size area) => new StackPanel
    {
        Width = area.Width,
        Height = area.Height,
        Padding = new Thickness(48),
        Spacing = 16,
        Children =
        {
            new TextBlock { Text = Strings.Get("RecoveryCodeTitle"), FontSize = 24, TextWrapping = TextWrapping.Wrap },
            new TextBlock { Text = Strings.Get("RecoveryCodeBody"), TextWrapping = TextWrapping.Wrap },
            new TextBlock { Text = code, FontFamily = new FontFamily("Consolas"), FontSize = 18, TextWrapping = TextWrapping.Wrap },
        },
    };
}
