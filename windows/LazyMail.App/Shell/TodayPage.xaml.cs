using Microsoft.UI.Xaml.Controls;
using Windows.Globalization.DateTimeFormatting;

namespace LazyMail;

public sealed partial class TodayPage : Page
{
    public TodayPage()
    {
        InitializeComponent();
        var now = DateTime.Now;
        Greeting.Text = Strings.Get(now.Hour switch { >= 5 and < 12 => "GreetingMorning", >= 12 and < 18 => "GreetingAfternoon", _ => "GreetingEvening" });
        Date.Text = new DateTimeFormatter("dayofweek month day", [Strings.Get("DateLanguage")]).Format(now);
    }
}
