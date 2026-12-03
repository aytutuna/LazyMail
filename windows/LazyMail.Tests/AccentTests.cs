using System.Xml.Linq;

namespace LazyMail.Tests;

public class AccentTests
{
    static readonly (string Name, Neutrals Palette, Func<Accent, Rgb> Shade, Func<Accent, Rgb> Wash)[] Themes =
    [
        ("light", Neutrals.Light, a => a.Light, a => a.LightWash),
        ("dark", Neutrals.Dark, a => a.Dark, a => a.DarkWash),
    ];

    public static IEnumerable<object[]> FixedAccents() => Accent.Fixed.Select(a => new object[] { a.Key });

    [Theory]
    [MemberData(nameof(FixedAccents))]
    public void AccentReadsOnPaneBackgroundAndWashInBothThemes(string key)
    {
        var accent = Accent.Fixed.Single(a => a.Key == key);
        foreach (var (name, palette, shade, wash) in Themes)
        {
            Assert.True(Rgb.Contrast(shade(accent), palette.Pane) >= 4.5, $"{key} on the {name} pane");
            Assert.True(Rgb.Contrast(shade(accent), palette.Background) >= 4.5, $"{key} on the {name} background");
            Assert.True(Rgb.Contrast(shade(accent), palette.Selected) >= 4.5, $"{key} on the {name} selection");
            Assert.True(Rgb.Contrast(shade(accent), wash(accent)) >= 4.5, $"{key} on its {name} wash");
        }
    }

    [Theory]
    [MemberData(nameof(FixedAccents))]
    public void ButtonTextReadsOnTheAccent(string key)
    {
        var accent = Accent.Fixed.Single(a => a.Key == key);
        foreach (var (name, palette, shade, _) in Themes)
            Assert.True(Rgb.Contrast(palette.OnAccent, shade(accent)) >= 4.5, $"{key} button text in {name}");
    }

    [Fact]
    public void NeutralTextReadsOnItsSurfaces()
    {
        foreach (var (name, p, _, _) in Themes)
        {
            Assert.True(Rgb.Contrast(p.Text, p.Pane) >= 4.5, $"text on the {name} pane");
            Assert.True(Rgb.Contrast(p.Text, p.Background) >= 4.5, $"text on the {name} background");
            Assert.True(Rgb.Contrast(p.Text, p.Selected) >= 4.5, $"text on the {name} selection");
            Assert.True(Rgb.Contrast(p.TextSecondary, p.Pane) >= 4.5, $"secondary text on the {name} pane");
            Assert.True(Rgb.Contrast(p.TextSecondary, p.Background) >= 4.5, $"secondary text on the {name} background");
            Assert.True(Rgb.Contrast(p.NoticeText, p.NoticeBackground) >= 4.5, $"notice text in {name}");
        }
    }

    [Fact]
    public void GreenIsTheDefault()
    {
        Assert.Same(Accent.Green, Accent.Pick(null, null));
        Assert.Same(Accent.Green, Accent.Pick("nonsense", null));
        Assert.Same(Accent.Plum, Accent.Pick("plum", null));
        Assert.Same(Accent.Blue, Accent.Pick("blue", Accent.Plum));
    }

    [Fact]
    public void SystemChoiceNeedsAReadableShade()
    {
        // A pale yellow has no shade that reads on the light pane, so the choice is not offered and a saved
        // "system" falls back to green.
        var pale = new[] { Rgb.Parse("#FFF100"), Rgb.Parse("#F0E000") };
        var light = new[] { Rgb.Parse("#0078D4"), Rgb.Parse("#005A9E") };
        Assert.Null(Accent.FromSystem(pale, light));
        Assert.Null(Accent.FromSystem(light, new[] { Rgb.Parse("#202020") }));
        Assert.Same(Accent.Green, Accent.Pick(Accent.SystemKey, null));
    }

    [Fact]
    public void SystemChoiceTakesTheFirstReadableShadeAndReadsEverywhere()
    {
        var shades = new[] { Rgb.Parse("#F7630C"), Rgb.Parse("#CA5010"), Rgb.Parse("#A33F0B"), Rgb.Parse("#7A2E08") };
        var lighter = new[] { Rgb.Parse("#FF8C3A"), Rgb.Parse("#FFAA66") };
        var system = Accent.FromSystem(shades, lighter);
        Assert.NotNull(system);
        Assert.NotEqual(shades[0], system.Light);
        Assert.Same(system, Accent.Pick(Accent.SystemKey, system));
        foreach (var (name, palette, shade, wash) in Themes)
        {
            Assert.True(Accent.Reads(shade(system), wash(system), palette), name);
        }
    }

    [Fact]
    public void PickerOffersTheSystemAccentOnlyWhenThereIsOne()
    {
        Assert.Equal(new[] { "green", "plum", "blue" }, Accent.Offered(null).Select(a => a.Key));
        var system = Accent.FromSystem([Rgb.Parse("#0078D4"), Rgb.Parse("#005A9E")], [Rgb.Parse("#4CC2FF")]);
        Assert.NotNull(system);
        Assert.Equal(new[] { "green", "plum", "blue", Accent.SystemKey }, Accent.Offered(system).Select(a => a.Key));
        Assert.Same(system, Accent.Pick(Accent.SystemKey, system));
    }

    static readonly XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";
    static readonly XNamespace Ui = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

    static Dictionary<string, Dictionary<string, XElement>> LoadThemes()
    {
        var doc = XDocument.Load(Path.Combine(AppContext.BaseDirectory, "Colors.xaml"));
        return doc.Root!.Element(Ui + "ResourceDictionary.ThemeDictionaries")!.Elements(Ui + "ResourceDictionary")
            .ToDictionary(d => (string)d.Attribute(X + "Key")!, d => d.Elements().ToDictionary(e => (string)e.Attribute(X + "Key")!));
    }

    [Fact]
    public void ColorsXamlHoldsTheSameValues()
    {
        var themes = LoadThemes();
        foreach (var (name, n, shade, wash, mark) in new[]
        {
            ("Light", Neutrals.Light, Accent.Green.Light, Accent.Green.LightWash, Rgb.Parse("#4B7A0B")),
            ("Dark", Neutrals.Dark, Accent.Green.Dark, Accent.Green.DarkWash, Rgb.Parse("#A3D15C")),
        })
        {
            var expected = new Dictionary<string, Rgb>
            {
                ["AlazyBackground"] = n.Background, ["AlazyPane"] = n.Pane, ["AlazyLine"] = n.Line, ["AlazyText"] = n.Text,
                ["AlazyTextSecondary"] = n.TextSecondary, ["AlazyOnAccent"] = n.OnAccent, ["AlazySelected"] = n.Selected,
                ["AlazyNoticeBackground"] = n.NoticeBackground, ["AlazyNoticeText"] = n.NoticeText,
                ["AlazyAccent"] = shade, ["AlazyAccentWash"] = wash, ["AlazyAccentMark"] = mark,
                ["AccentFillColorDefaultBrush"] = shade, ["AccentFillColorSecondaryBrush"] = shade, ["AccentFillColorTertiaryBrush"] = shade,
                ["AccentTextFillColorPrimaryBrush"] = shade, ["AccentTextFillColorSecondaryBrush"] = shade, ["AccentTextFillColorTertiaryBrush"] = shade,
            };
            foreach (var (key, color) in expected)
                Assert.Equal(color, Rgb.Parse((string)themes[name][key].Attribute("Color")!));
        }
    }

    [Fact]
    public void EveryThemeHoldsTheSameKeys()
    {
        var themes = LoadThemes();
        Assert.Equal(new[] { "Dark", "HighContrast", "Light" }, themes.Keys.Order());
        Assert.Equal(themes["Light"].Keys.Order(), themes["Dark"].Keys.Order());
        // A contrast theme brings WinUI's own resources for the control aliases, so only our keys are there.
        var own = (string k) => k.StartsWith("Alazy");
        Assert.Equal(themes["Light"].Keys.Where(own).Order(), themes["HighContrast"].Keys.Order());
        foreach (var element in themes["HighContrast"].Values)
            Assert.StartsWith("{ThemeResource SystemColor", (string)element.Attribute("Color")!);
    }
}
