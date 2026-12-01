using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

public sealed partial class TodayPage : Page
{
    public TodayPage()
    {
        InitializeComponent();
        var now = DateTime.Now;
        Greeting.Text = Strings.Get(now.Hour switch { < 12 => "GreetingMorning", < 18 => "GreetingAfternoon", _ => "GreetingEvening" });
        Date.Text = now.ToString("dddd, MMMM d");
    }
}
