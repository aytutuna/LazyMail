namespace LazyMail.Tests;

public class AttachmentFileTests
{
    [Theory]
    [InlineData("statement.pdf", "statement.pdf")]
    [InlineData("..\\..\\Windows\\evil.dll", "evil.dll")]
    [InlineData("../../etc/passwd", "passwd")]
    [InlineData("C:\\Users\\me\\a.txt", "a.txt")]
    [InlineData("a<b>c:d\"e|f?g*.txt", "abcdefg.txt")]
    [InlineData("report.pdf. ", "report.pdf")]
    [InlineData("name...", "name")]
    [InlineData("  spaced.txt  ", "spaced.txt")]
    [InlineData("file.txt:stream", "file.txtstream")]
    [InlineData("", "attachment")]
    [InlineData(null, "attachment")]
    [InlineData("...", "attachment")]
    [InlineData("\u0001\u001f.txt", ".txt")]
    public void MakesANameThatStaysInTheFolder(string? given, string expected) =>
        Assert.Equal(expected, AttachmentFile.CleanName(given));

    [Fact]
    public void RemovesTheCharactersThatReverseAName()
    {
        // "invoice" + RLO + "gnp.exe" would read as invoiceexe.png.
        var clean = AttachmentFile.CleanName("invoice\u202Egnp.exe");
        Assert.Equal("invoicegnp.exe", clean);
        Assert.DoesNotContain(clean, c => c is >= '\u202A' and <= '\u202E' or >= '\u2066' and <= '\u2069' or '\u200E' or '\u200F' or '\u061C');
    }

    [Theory]
    [InlineData("CON")]
    [InlineData("con.txt")]
    [InlineData("NUL.tar.gz")]
    [InlineData("com1")]
    [InlineData("LPT9.pdf")]
    [InlineData("aux")]
    [InlineData("COM\u00B9.txt")]
    [InlineData("CONIN$")]
    [InlineData("prn . txt")]
    public void DoesNotNameAFileAfterADevice(string name)
    {
        var clean = AttachmentFile.CleanName(name);
        Assert.StartsWith("_", clean);
    }

    [Theory]
    [InlineData("console.txt")]
    [InlineData("com10.txt")]
    [InlineData("auxiliary.pdf")]
    public void LeavesNamesThatOnlyStartLikeADevice(string name) => Assert.Equal(name, AttachmentFile.CleanName(name));

    [Fact]
    public void KeepsALongNameShortWithItsExtension()
    {
        var clean = AttachmentFile.CleanName(new string('a', 400) + ".pdf");
        Assert.True(clean.Length <= 150);
        Assert.EndsWith(".pdf", clean);
    }

    [Fact]
    public void ACutNeverSplitsASurrogatePairOrAMark()
    {
        foreach (var tail in new[] { char.ConvertFromUtf32(0x1F600), "e" + (char)0x301 })
        {
            var clean = AttachmentFile.CleanName(new string('a', 145) + string.Concat(Enumerable.Repeat(tail, 20)) + ".pdf");
            Assert.Equal(new string('a', 145) + ".pdf", clean);
        }
    }

    [Theory]
    [InlineData("setup.exe")]
    [InlineData("SETUP.EXE")]
    [InlineData("invoice.pdf.exe")]
    [InlineData("invoice.exe.pdf")]
    [InlineData("archive.tar.js")]
    [InlineData("shortcut.lnk")]
    [InlineData("link.url")]
    [InlineData("page.hta")]
    [InlineData("script.js")]
    [InlineData("script.vbs")]
    [InlineData("script.ps1")]
    [InlineData("installer.msi")]
    [InlineData("disc.iso")]
    [InlineData("disc.img")]
    [InlineData("disk.vhd")]
    [InlineData("disk.vhdx")]
    [InlineData("macro.docm")]
    [InlineData("run.bat")]
    [InlineData("run.cmd")]
    [InlineData("tool.scr")]
    [InlineData("app.jar")]
    [InlineData("setup.exe.")]
    [InlineData("invoice.html")]
    [InlineData("invoice.HTM")]
    [InlineData("page.mht")]
    [InlineData("page.xhtml")]
    [InlineData("logo.svg")]
    [InlineData("addin.xll")]
    [InlineData("notes.one")]
    [InlineData("run.wsc")]
    [InlineData("run.sct")]
    [InlineData("setup.exe ")]
    [InlineData("..\\setup.exe")]
    [InlineData("macro.vb")]
    [InlineData("run.shs")]
    [InlineData("app.xbap")]
    [InlineData("addin.vsto")]
    [InlineData("tool.py")]
    [InlineData("tool.pyw")]
    [InlineData("trust.cer")]
    [InlineData("trust.CRT")]
    [InlineData("project.ade")]
    [InlineData("project.adp")]
    [InlineData("help.hlp")]
    [InlineData("setup.ins")]
    [InlineData("a.msu")]
    [InlineData("a.mst")]
    [InlineData("a.website")]
    [InlineData("a.bas")]
    [InlineData("a.mde")]
    [InlineData("a.jnlp")]
    [InlineData("a.theme")]
    [InlineData("a.xnk")]
    [InlineData("a.ksh")]
    [InlineData("a.csh")]
    [InlineData("a.pl")]
    public void WarnsForFilesThatRun(string name) => Assert.True(AttachmentFile.Warns(name), name);

    [Theory]
    [InlineData("statement.pdf")]
    [InlineData("photo.jpg")]
    [InlineData("notes.txt")]
    [InlineData("data.csv")]
    [InlineData("exe")]
    [InlineData("js")]
    [InlineData("readme")]
    [InlineData("archive.zip")]
    public void DoesNotWarnForOrdinaryFiles(string name) => Assert.False(AttachmentFile.Warns(name), name);

    [Theory]
    [InlineData("statement.pdf", "PDF", ".pdf")]
    [InlineData("archive.tar.gz", "GZ", ".gz")]
    [InlineData("Makefile", "All files", ".")]
    [InlineData("attachment", "All files", ".")]
    [InlineData("Scan 02.12 final", "All files", ".")]
    [InlineData("Notes v1.2 draft", "All files", ".")]
    [InlineData("data.abcdefghijklmnopq", "All files", ".")]
    [InlineData("data.abcdefghijklmnop", "ABCDEFGHIJKLMNOP", ".abcdefghijklmnop")]
    public void OffersTheFilesOwnTypeOrAllFiles(string name, string label, string extension) =>
        Assert.Equal((label, extension), AttachmentFile.SaveType(name, "All files"));

    [Theory]
    [InlineData("report.pdf", "report")]
    [InlineData("Scan 02.12 final", "Scan 02.12 final")]
    [InlineData("data.abcdefghijklmnopq", "data.abcdefghijklmnopq")]
    [InlineData("README", "README")]
    public void SuggestsTheNameTheTypeLeavesWhole(string name, string suggested) =>
        Assert.Equal(suggested, AttachmentFile.SuggestedName(name));

    [Theory]
    [InlineData(0u, "0 B")]
    [InlineData(1023u, "1023 B")]
    [InlineData(1024u, "1 KB")]
    [InlineData(1536u, "2 KB")]
    [InlineData(1048576u, "1 MB")]
    [InlineData(2621440u, "2.5 MB")]
    public void SaysHowBigAFileIs(uint bytes, string expected)
    {
        var before = System.Globalization.CultureInfo.CurrentCulture;
        System.Globalization.CultureInfo.CurrentCulture = System.Globalization.CultureInfo.GetCultureInfo("en-US");
        try
        {
            Assert.Equal(expected, AttachmentFile.SizeText(bytes));
        }
        finally
        {
            System.Globalization.CultureInfo.CurrentCulture = before;
        }
    }

    [Fact]
    public void MarksASavedFileAsFromTheInternet()
    {
        var folder = Path.Combine(Path.GetTempPath(), "alazy-attach-" + Guid.NewGuid());
        Directory.CreateDirectory(folder);
        try
        {
            var path = Path.Combine(folder, "a.pdf");
            AttachmentFile.Save(path, [1, 2, 3]);
            Assert.Equal<byte>([1, 2, 3], File.ReadAllBytes(path));
            var mark = File.ReadAllText(path + ":Zone.Identifier");
            Assert.Contains("[ZoneTransfer]", mark);
            Assert.Contains("ZoneId=3", mark);
        }
        finally
        {
            Directory.Delete(folder, true);
        }
    }

    [Fact]
    public void KeepsTheOldFileAndLeavesNothingBehindWhenTheWriteFails()
    {
        var folder = Path.Combine(Path.GetTempPath(), "alazy-attach-" + Guid.NewGuid());
        Directory.CreateDirectory(folder);
        try
        {
            var path = Path.Combine(folder, "a.pdf");
            File.WriteAllBytes(path, [9, 9]);
            // A directory in the way of the move makes the last step fail after the data was written.
            var blocked = Path.Combine(folder, "b.pdf");
            Directory.CreateDirectory(blocked);
            Assert.ThrowsAny<Exception>(() => AttachmentFile.Save(blocked, [1, 2, 3]));
            Assert.Equal<byte>([9, 9], File.ReadAllBytes(path));
            Assert.Equal([path, blocked], Directory.GetFileSystemEntries(folder).Order().ToArray());
        }
        finally
        {
            Directory.Delete(folder, true);
        }
    }
}
