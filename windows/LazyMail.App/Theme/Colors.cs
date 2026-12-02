using System.Globalization;

namespace LazyMail;

readonly record struct Rgb(byte R, byte G, byte B)
{
    public static Rgb Parse(string hex)
    {
        var h = hex.TrimStart('#');
        return new Rgb(
            byte.Parse(h[0..2], NumberStyles.HexNumber),
            byte.Parse(h[2..4], NumberStyles.HexNumber),
            byte.Parse(h[4..6], NumberStyles.HexNumber));
    }

    public override string ToString() => $"#{R:X2}{G:X2}{B:X2}";

    // The part of this colour in a mix with `other`, as a share from 0 to 1.
    public Rgb Over(Rgb other, double share) => new(
        (byte)Math.Round(R * share + other.R * (1 - share)),
        (byte)Math.Round(G * share + other.G * (1 - share)),
        (byte)Math.Round(B * share + other.B * (1 - share)));

    double Luminance()
    {
        static double Channel(byte c)
        {
            var s = c / 255.0;
            return s <= 0.04045 ? s / 12.92 : Math.Pow((s + 0.055) / 1.055, 2.4);
        }
        return 0.2126 * Channel(R) + 0.7152 * Channel(G) + 0.0722 * Channel(B);
    }

    public static double Contrast(Rgb a, Rgb b)
    {
        var (hi, lo) = (a.Luminance(), b.Luminance());
        if (hi < lo) (hi, lo) = (lo, hi);
        return (hi + 0.05) / (lo + 0.05);
    }
}

// The warm neutrals of design E. Colors.xaml holds the same values; a test keeps the two in step.
sealed record Neutrals(
    Rgb Background, Rgb Pane, Rgb Line, Rgb Text, Rgb TextSecondary, Rgb OnAccent, Rgb Selected, Rgb NoticeBackground, Rgb NoticeText)
{
    public static readonly Neutrals Light = new(
        Rgb.Parse("#F4F1EC"), Rgb.Parse("#FFFDFA"), Rgb.Parse("#E6E0D6"), Rgb.Parse("#1F1B18"), Rgb.Parse("#5F5851"),
        Rgb.Parse("#FFFFFF"), Rgb.Parse("#ECE6DC"), Rgb.Parse("#FFF1CC"), Rgb.Parse("#5D4500"));

    public static readonly Neutrals Dark = new(
        Rgb.Parse("#1F1D1B"), Rgb.Parse("#2A2725"), Rgb.Parse("#3E3A36"), Rgb.Parse("#F4F0EB"), Rgb.Parse("#B9B2AA"),
        Rgb.Parse("#1C1C1E"), Rgb.Parse("#38342F"), Rgb.Parse("#4A3B00"), Rgb.Parse("#FFE9A0"));
}
