using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.UI;
using Windows.UI.ViewManagement;

namespace LazyMail;

// Puts the person's accent into the theme brushes. The brushes are the ones Colors.xaml defines, so
// every control that refers to them follows without being rebuilt.
static class Appearance
{
    static readonly string[] Shade =
    [
        "AlazyAccent", "AccentFillColorDefaultBrush", "AccentFillColorSecondaryBrush", "AccentFillColorTertiaryBrush",
        "AccentTextFillColorPrimaryBrush", "AccentTextFillColorSecondaryBrush", "AccentTextFillColorTertiaryBrush",
    ];

    static Color ToColor(Rgb c) => Color.FromArgb(255, c.R, c.G, c.B);

    // Null when the user's Windows colour has no shade that reads in both themes.
    public static Accent? SystemAccent()
    {
        var ui = new UISettings();
        var lightRow = new[] { UIColorType.Accent, UIColorType.AccentDark1, UIColorType.AccentDark2, UIColorType.AccentDark3 };
        var darkRow = new[] { UIColorType.Accent, UIColorType.AccentLight1, UIColorType.AccentLight2, UIColorType.AccentLight3 };
        Rgb Get(UIColorType t) { var c = ui.GetColorValue(t); return new Rgb(c.R, c.G, c.B); }
        return Accent.FromSystem(lightRow.Select(Get), darkRow.Select(Get));
    }

    public static Accent Current(LocalSettings settings) => Accent.Pick(settings.Get<string?>(LocalKeys.AccentChoice, null), SystemAccent());

    public static void Apply(Accent accent)
    {
        foreach (var merged in Application.Current.Resources.MergedDictionaries)
        {
            foreach (var (theme, shade, wash) in new[] { ("Light", accent.Light, accent.LightWash), ("Dark", accent.Dark, accent.DarkWash) })
            {
                if (!merged.ThemeDictionaries.TryGetValue(theme, out var found) || found is not ResourceDictionary colors || !colors.ContainsKey("AlazyAccent")) continue;
                foreach (var key in Shade) ((SolidColorBrush)colors[key]).Color = ToColor(shade);
                ((SolidColorBrush)colors["AlazyAccentWash"]).Color = ToColor(wash);
                ((SolidColorBrush)colors["AlazyAccentMark"]).Color = ToColor(accent.Light);
            }
        }
    }
}
