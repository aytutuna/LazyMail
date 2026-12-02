using System.Globalization;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.ApplicationModel.Resources;
using Windows.Globalization.DateTimeFormatting;

namespace LazyMail;

public sealed partial class TodayPage : Page
{
    public TodayPage()
    {
        InitializeComponent();
        var now = DateTime.Now;
        Greeting.Text = Strings.Get(now.Hour switch { >= 5 and < 12 => "GreetingMorning", >= 12 and < 18 => "GreetingAfternoon", _ => "GreetingEvening" });
        Date.Text = new DateTimeFormatter("dayofweek month day", [ResourceLanguage()]).Format(now);
    }

    // The language the strings were picked in, so the date reads in the same one as the greeting.
    static string ResourceLanguage()
    {
        var language = new ResourceManager().CreateResourceContext().QualifierValues["Language"].Split(';')[0];
        return language.Length > 0 ? language : CultureInfo.CurrentUICulture.Name;
    }
}
