using System.Globalization;
using Microsoft.UI.Xaml.Controls;
using Windows.Globalization.DateTimeFormatting;

namespace LazyMail;

public sealed partial class TodayPage : Page
{
    public TodayPage()
    {
        InitializeComponent();
        var now = DateTime.Now;
        Greeting.Text = Strings.Get(now.Hour switch { < 12 => "GreetingMorning", < 18 => "GreetingAfternoon", _ => "GreetingEvening" });
        Date.Text = new DateTimeFormatter("dayofweek month day", [CultureInfo.CurrentUICulture.Name]).Format(now);
    }
}
