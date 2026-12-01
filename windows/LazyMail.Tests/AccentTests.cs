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
    public void ColorsXamlHoldsTheSameValues()
    {
        var xaml = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Colors.xaml"));
        foreach (var neutrals in new[] { Neutrals.Light, Neutrals.Dark })
            foreach (var c in new[] { neutrals.Background, neutrals.Pane, neutrals.Line, neutrals.Text, neutrals.TextSecondary,
                         neutrals.OnAccent, neutrals.Selected, neutrals.NoticeBackground, neutrals.NoticeText })
                Assert.Contains($"\"{c}\"", xaml, StringComparison.OrdinalIgnoreCase);
        foreach (var c in new[] { Accent.Green.Light, Accent.Green.LightWash, Accent.Green.Dark, Accent.Green.DarkWash })
            Assert.Contains($"\"{c}\"", xaml, StringComparison.OrdinalIgnoreCase);
    }
}
