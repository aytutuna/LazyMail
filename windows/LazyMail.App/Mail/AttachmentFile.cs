using System.Globalization;
using System.Text;

namespace LazyMail;

// What saving an attachment needs to get right: a name that cannot leave the folder or hide its
// real extension, a warning for files that run, and the mark that tells Windows the file came
// from the internet.
static class AttachmentFile
{
    const int MaxName = 150;

    static readonly HashSet<string> Reserved = new(StringComparer.OrdinalIgnoreCase)
    {
        "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$",
        "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    };

    // Files that run when opened, or that open something that does, or that Windows treats as a program.
    static readonly HashSet<string> Runs = new(StringComparer.OrdinalIgnoreCase)
    {
        "exe", "com", "scr", "pif", "bat", "cmd", "ps1", "psm1", "psd1", "ps1xml", "vbs", "vbe", "js", "jse",
        "wsf", "wsh", "ws", "hta", "msi", "msp", "msix", "msixbundle", "appx", "appxbundle", "appinstaller",
        "lnk", "url", "iso", "img", "vhd", "vhdx", "dll", "cpl", "reg", "jar", "chm", "gadget", "application",
        "ocx", "sys", "inf", "scf", "msc", "diagcab", "rdp", "library-ms", "search-ms", "searchconnector-ms",
        "settingcontent-ms", "appref-ms", "html", "htm", "mht", "mhtml", "xhtml", "svg", "xll", "one", "wsc", "sct", "docm", "dotm", "xlsm", "xltm", "xlam", "pptm", "potm", "ppam", "sldm",
        "vb", "shs", "xbap", "vsto", "py", "pyw", "cer", "crt", "ade", "adp", "hlp", "ins",
        "msu", "mst", "website", "bas", "mde", "jnlp", "theme", "xnk", "ksh", "csh", "pl",
    };

    public static string CleanName(string? name)
    {
        var text = name ?? "";
        text = text[(text.LastIndexOfAny(['/', '\\']) + 1)..];
        var clean = new StringBuilder(text.Length);
        foreach (var c in text)
        {
            if (c < ' ' || IsDirection(c) || "<>:\"|?*".Contains(c)) continue;
            clean.Append(c);
        }
        text = clean.ToString().TrimStart(' ').TrimEnd(' ', '.');
        var stem = text.Contains('.') ? text[..text.IndexOf('.')] : text;
        // Normalising turns the superscript digits Windows also reserves (COM1 with a superscript) into plain ones.
        if (Reserved.Contains(stem.TrimEnd(' ').Normalize(NormalizationForm.FormKC))) text = "_" + text;
        if (text.Length > MaxName)
        {
            var dot = text.LastIndexOf('.');
            var extension = dot > 0 && text.Length - dot <= 16 ? text[dot..] : "";
            // Cut where a text element ends, so a surrogate pair or a letter with its marks is not split.
            var keep = MaxName - extension.Length;
            var cut = StringInfo.ParseCombiningCharacters(text).Where(i => i <= keep).Max();
            text = text[..cut].TrimEnd(' ', '.') + extension;
        }
        return text.Length == 0 ? "attachment" : text;
    }

    // The writing-direction characters that can make a name read backwards, as in "gnp.exe".
    static bool IsDirection(char c) => (int)c is >= 0x202A and <= 0x202E or >= 0x2066 and <= 0x2069 or 0x200E or 0x200F or 0x061C;

    // Any extension of the name counts, not only the last: "invoice.exe.pdf" is one a person is
    // meant to misread, and "invoice.pdf.exe" is the one that runs.
    public static bool Warns(string? name)
    {
        var parts = CleanName(name).Split('.');
        return parts.Skip(1).Any(Runs.Contains);
    }

    // The one file type the save picker offers: the file's own, or "All files" for a name with
    // no extension, which the picker takes as ".". The picker rejects an extension with anything
    // but letters and digits, and a cleaned name like "Scan 02.12 final" can end in one.
    public static (string Label, string Extension) SaveType(string name, string anyFile) =>
        HasPlainExtension(name) ? (Path.GetExtension(name).TrimStart('.').ToUpperInvariant(), Path.GetExtension(name)) : (anyFile, ".");

    // The picker adds the chosen type's extension itself, so a name offered under a plain type loses
    // it; under "All files" nothing is added and the whole name stays.
    public static string SuggestedName(string name) =>
        HasPlainExtension(name) ? Path.GetFileNameWithoutExtension(name) : name;

    static bool HasPlainExtension(string name)
    {
        var extension = Path.GetExtension(name);
        return extension.Length is > 1 and <= 17 && extension.Skip(1).All(char.IsAsciiLetterOrDigit);
    }

    public static string SizeText(uint bytes) => bytes switch
    {
        < 1024 => string.Format(Strings.Get("SizeBytes"), bytes),
        < 1024 * 1024 => string.Format(Strings.Get("SizeKilobytes"), (bytes + 512) / 1024),
        _ => string.Format(Strings.Get("SizeMegabytes"), bytes / 1048576.0),
    };

    // Written beside the target and moved over it, so a failed write leaves neither a cut-off file
    // nor a truncated one the person chose to replace.
    public static void Save(string path, byte[] data)
    {
        var temp = path + "." + Guid.NewGuid().ToString("N")[..8] + ".part";
        try
        {
            File.WriteAllBytes(temp, data);
            try
            {
                File.WriteAllText(temp + ":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n");
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                // A drive without alternate streams cannot carry the mark.
            }
            File.Move(temp, path, overwrite: true);
        }
        catch
        {
            File.Delete(temp);
            throw;
        }
    }
}
