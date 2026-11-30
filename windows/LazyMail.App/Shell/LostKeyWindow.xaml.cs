using Microsoft.UI.Xaml;

namespace LazyMail;

public sealed partial class LostKeyWindow : Window
{
    public LostKeyWindow(string title, string body)
    {
        InitializeComponent();
        Title = Strings.Get(title);
        Body.Text = Strings.Get(body + "/Text");
    }

    void OnClose(object sender, RoutedEventArgs e) => Close();
}
