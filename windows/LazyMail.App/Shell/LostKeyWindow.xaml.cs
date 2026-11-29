using Microsoft.UI.Xaml;

namespace LazyMail;

public sealed partial class LostKeyWindow : Window
{
    public LostKeyWindow()
    {
        InitializeComponent();
        Title = Strings.Get("LostKeyTitle");
    }

    void OnClose(object sender, RoutedEventArgs e) => Close();
}
