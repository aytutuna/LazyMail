using System.Runtime.InteropServices;

namespace LazyMail.Tests;

public class TrayIconTests
{
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string? title);

    [DllImport("user32.dll")]
    static extern IntPtr SendMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    [Fact]
    public void ItsWindowTakesTheMenuCommands()
    {
        var run = new List<int>();
        using var tray = new TrayIcon("Alazy", new Rgb(75, 122, 11), [(1, "Open"), (3, "Quit")], run.Add);
        var window = FindWindowExW(IntPtr.Zero, IntPtr.Zero, TrayIcon.WindowClass, null);
        Assert.NotEqual(IntPtr.Zero, window);
        SendMessageW(window, 0x0111, new IntPtr(3), IntPtr.Zero);
        SendMessageW(window, 0x0111, new IntPtr(1), IntPtr.Zero);
        Assert.Equal([3, 1], run);
    }

    [Fact]
    public void ALaterIconDoesNotInheritTheEarlierOnesCallback()
    {
        var first = new List<int>();
        var second = new List<int>();
        var tray = new TrayIcon("Alazy", new Rgb(75, 122, 11), [(1, "Open")], first.Add);
        tray.Dispose();
        tray = null;
        GC.Collect();
        GC.WaitForPendingFinalizers();
        using var later = new TrayIcon("Alazy", new Rgb(75, 122, 11), [(1, "Open")], second.Add);
        var window = FindWindowExW(IntPtr.Zero, IntPtr.Zero, TrayIcon.WindowClass, null);
        Assert.NotEqual(IntPtr.Zero, window);
        SendMessageW(window, 0x0111, new IntPtr(1), IntPtr.Zero);
        Assert.Empty(first);
        Assert.Equal([1], second);
    }
}
