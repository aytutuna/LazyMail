namespace LazyMail.Tests;

public class LocalSettingsTests : IDisposable
{
    readonly string dir = Path.Combine(Path.GetTempPath(), "alazy-test-" + Guid.NewGuid());

    string SettingsFile => Path.Combine(dir, "device.json");

    public void Dispose()
    {
        if (Directory.Exists(dir)) Directory.Delete(dir, true);
    }

    [Fact]
    public void GivesTheFallbackBeforeAnythingIsSet()
    {
        var settings = new LocalSettings(SettingsFile);
        Assert.Equal(900, settings.Get(LocalKeys.WindowWidth, 900));
        Assert.False(settings.Get(LocalKeys.FirstRunDone, false));
    }

    [Fact]
    public void KeepsValuesAcrossInstances()
    {
        var settings = new LocalSettings(SettingsFile);
        settings.Set(LocalKeys.WindowWidth, 1234);
        settings.Set(LocalKeys.Tray, true);

        var again = new LocalSettings(SettingsFile);
        Assert.Equal(1234, again.Get(LocalKeys.WindowWidth, 0));
        Assert.True(again.Get(LocalKeys.Tray, false));
    }

    [Fact]
    public void StartsAgainFromACorruptFileAndKeepsIt()
    {
        Directory.CreateDirectory(dir);
        File.WriteAllText(SettingsFile, "{ not json");
        var settings = new LocalSettings(SettingsFile);
        Assert.Equal(7, settings.Get(LocalKeys.WindowX, 7));
        Assert.True(File.Exists(SettingsFile + ".bad"));

        settings.Set(LocalKeys.WindowX, 3);
        Assert.Equal(3, new LocalSettings(SettingsFile).Get(LocalKeys.WindowX, 0));
    }

    [Fact]
    public void StartsWithTheDefaultsWhenTheFileIsLocked()
    {
        Directory.CreateDirectory(dir);
        File.WriteAllText(SettingsFile, "{\"window.x\": 5}");
        using var held = new FileStream(SettingsFile, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
        Assert.Equal(7, new LocalSettings(SettingsFile).Get(LocalKeys.WindowX, 7));
    }

    [Fact]
    public void GivesTheFallbackForAValueOfTheWrongType()
    {
        Directory.CreateDirectory(dir);
        File.WriteAllText(SettingsFile, "{\"window.width\": \"wide\"}");
        Assert.Equal(900, new LocalSettings(SettingsFile).Get(LocalKeys.WindowWidth, 900));
    }

    [Fact]
    public void KeepsTheOtherValuesWhenOneIsChanged()
    {
        var settings = new LocalSettings(SettingsFile);
        settings.Set(LocalKeys.WindowX, 1);
        settings.Set(LocalKeys.WindowY, 2);
        settings.Set(LocalKeys.WindowX, 5);
        var again = new LocalSettings(SettingsFile);
        Assert.Equal(5, again.Get(LocalKeys.WindowX, 0));
        Assert.Equal(2, again.Get(LocalKeys.WindowY, 0));
        Assert.False(File.Exists(SettingsFile + ".tmp"));
    }

    [Fact]
    public void ALockedFileIsNotOverwrittenByALaterSet()
    {
        Directory.CreateDirectory(dir);
        File.WriteAllText(SettingsFile, "{\"window.x\":5,\"tray\":true}");
        LocalSettings settings;
        using (new FileStream(SettingsFile, FileMode.Open, FileAccess.ReadWrite, FileShare.None))
        {
            settings = new LocalSettings(SettingsFile);
            settings.Set(LocalKeys.WindowY, 9);
        }
        Assert.Contains("window.x", File.ReadAllText(SettingsFile));
        Assert.Equal(7, new LocalSettings(SettingsFile).Get(LocalKeys.WindowY, 7));

        settings.Set(LocalKeys.WindowWidth, 800);
        var again = new LocalSettings(SettingsFile);
        Assert.Equal(5, again.Get(LocalKeys.WindowX, 0));
        Assert.True(again.Get(LocalKeys.Tray, false));
        Assert.Equal(9, again.Get(LocalKeys.WindowY, 0));
        Assert.Equal(800, again.Get(LocalKeys.WindowWidth, 0));
    }

    [Fact]
    public void AFileThatCannotBeWrittenEndsQuietly()
    {
        var settings = new LocalSettings(SettingsFile);
        settings.Set(LocalKeys.WindowX, 1);
        using (new FileStream(SettingsFile, FileMode.Open, FileAccess.Read, FileShare.None))
            settings.Set(LocalKeys.WindowY, 2);
        Assert.Equal(2, settings.Get(LocalKeys.WindowY, 0));

        settings.Set(LocalKeys.WindowWidth, 3);
        var again = new LocalSettings(SettingsFile);
        Assert.Equal(1, again.Get(LocalKeys.WindowX, 0));
        Assert.Equal(2, again.Get(LocalKeys.WindowY, 0));
        Assert.Equal(3, again.Get(LocalKeys.WindowWidth, 0));
    }
}
