namespace LazyMail;

// An accent colour in its light and dark shade, each with the wash used behind selected items and
// proposal blocks. Every shade reaches 4.5:1 on the pane, the background, the selection and its wash.
sealed record Accent(string Key, Rgb Light, Rgb LightWash, Rgb Dark, Rgb DarkWash)
{
    public const string SystemKey = "system";

    public static readonly Accent Green = new("green", Rgb.Parse("#46730A"), Rgb.Parse("#EEF4E3"), Rgb.Parse("#A3D15C"), Rgb.Parse("#2A3A1A"));
    public static readonly Accent Plum = new("plum", Rgb.Parse("#B0268F"), Rgb.Parse("#F8E8F3"), Rgb.Parse("#E975CA"), Rgb.Parse("#37222F"));
    public static readonly Accent Blue = new("blue", Rgb.Parse("#0067C0"), Rgb.Parse("#E2EEF9"), Rgb.Parse("#4CC2FF"), Rgb.Parse("#1F3547"));

    public static Accent[] Fixed { get; } = [Green, Plum, Blue];

    // What the picker lists: the three fixed accents, and the Windows one when it has a readable shade.
    public static Accent[] Offered(Accent? system) => system is null ? Fixed : [.. Fixed, system];

    // The saved choice, or green when it is missing, unknown, or the system accent has no readable shade.
    public static Accent Pick(string? key, Accent? system) =>
        key == SystemKey && system is not null ? system : Fixed.FirstOrDefault(a => a.Key == key) ?? Green;

    // forLight runs from the user's colour towards darker shades, forDark towards lighter ones; the first
    // shade of each that reads on the pane, the background, the selection and its wash is used. Null when a theme has none, and the
    // picker then leaves the system accent out.
    public static Accent? FromSystem(IEnumerable<Rgb> forLight, IEnumerable<Rgb> forDark)
    {
        var white = new Rgb(255, 255, 255);
        var light = First(forLight, c => c.Over(white, 0.10), Neutrals.Light);
        var dark = First(forDark, c => c.Over(Neutrals.Dark.Background, 0.20), Neutrals.Dark);
        if (light is null || dark is null) return null;
        return new Accent(SystemKey, light.Value.Shade, light.Value.Wash, dark.Value.Shade, dark.Value.Wash);
    }

    static (Rgb Shade, Rgb Wash)? First(IEnumerable<Rgb> shades, Func<Rgb, Rgb> wash, Neutrals on)
    {
        foreach (var shade in shades)
        {
            var w = wash(shade);
            if (Reads(shade, w, on)) return (shade, w);
        }
        return null;
    }

    public static bool Reads(Rgb shade, Rgb wash, Neutrals on) =>
        Rgb.Contrast(shade, on.Pane) >= 4.5 && Rgb.Contrast(shade, on.Background) >= 4.5 &&
        Rgb.Contrast(shade, on.Selected) >= 4.5 && Rgb.Contrast(shade, wash) >= 4.5;
}
