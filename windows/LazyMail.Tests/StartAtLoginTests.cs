using Microsoft.Win32;

namespace LazyMail.Tests;

public class StartAtLoginTests : IDisposable
{
    // A key of the test's own: the real Run key is never written.
    readonly string runKey = @"Software\AlazyTest-" + Guid.NewGuid() + @"\Run";

    public void Dispose() => Registry.CurrentUser.DeleteSubKeyTree(Path.GetDirectoryName(runKey)!, false);

    [Fact]
    public void WritesTheCommandThatStartsTheAppInTheTray()
    {
        var login = new StartAtLogin(runKey);
        Assert.Null(login.Command());
        login.Set(true, @"C:\Program Files\Alazy\LazyMail.exe");
        Assert.Equal(@"""C:\Program Files\Alazy\LazyMail.exe"" --tray", login.Command());
    }

    [Fact]
    public void WritingAgainPointsAtTheCopyThatIsRunning()
    {
        var login = new StartAtLogin(runKey);
        login.Set(true, @"C:\old\LazyMail.exe");
        login.Set(true, @"C:\new\LazyMail.exe");
        Assert.Equal(@"""C:\new\LazyMail.exe"" --tray", login.Command());
    }

    [Fact]
    public void TurningItOffRemovesTheValueAndLeavesOthersAlone()
    {
        using (var key = Registry.CurrentUser.CreateSubKey(runKey)) key.SetValue("Other", "other.exe");
        var login = new StartAtLogin(runKey);
        login.Set(true, @"C:\a\LazyMail.exe");
        login.Set(false, @"C:\a\LazyMail.exe");
        Assert.Null(login.Command());
        using var after = Registry.CurrentUser.OpenSubKey(runKey);
        Assert.Equal("other.exe", after!.GetValue("Other"));
    }

    [Fact]
    public void TurningItOffWithNothingWrittenIsFine()
    {
        new StartAtLogin(runKey).Set(false, @"C:\a\LazyMail.exe");
    }
}
