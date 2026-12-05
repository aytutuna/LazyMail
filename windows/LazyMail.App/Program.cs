using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;

namespace LazyMail;

static class Program
{
    const string InstanceKey = "alazy-main";

    [STAThread]
    static int Main()
    {
        WinRT.ComWrappersSupport.InitializeComWrappers();
        WaitForPreviousCopy();
        if (!OwnsInstance()) return 0;
        Environment.SetEnvironmentVariable("WEBVIEW2_USER_DATA_FOLDER", AppData.WebViewDir);
        Application.Start(p =>
        {
            SynchronizationContext.SetSynchronizationContext(
                new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            _ = new App();
        });
        return 0;
    }

    // A restart names the copy it replaces; until that has exited it would still own the instance key.
    static void WaitForPreviousCopy()
    {
        if (RestartArguments.PidToWaitFor(Environment.GetCommandLineArgs().Skip(1)) is not { } pid) return;
        try
        {
            using var old = System.Diagnostics.Process.GetProcessById(pid);
            old.WaitForExit(60000);
        }
        catch (ArgumentException)
        {
            // Already gone.
        }
    }

    // A second launch hands over to the running copy, so two processes never share the stores.
    static bool OwnsInstance()
    {
        var instance = AppInstance.FindOrRegisterForKey(InstanceKey);
        if (instance.IsCurrent)
        {
            instance.Activated += (_, _) => App.Running?.Show();
            return true;
        }
        var args = AppInstance.GetCurrent().GetActivatedEventArgs();
        using var done = new ManualResetEvent(false);
        Task.Run(async () =>
        {
            try
            {
                await instance.RedirectActivationToAsync(args);
            }
            catch (Exception)
            {
                // The running copy may be closing; this one exits either way.
            }
            finally
            {
                done.Set();
            }
        });
        // The redirect needs this thread's message loop while it waits.
        CoWaitForMultipleObjects(0, 15000, 1, [done.SafeWaitHandle.DangerousGetHandle()], out _);
        return false;
    }

    [DllImport("ole32.dll")]
    static extern uint CoWaitForMultipleObjects(uint flags, uint timeout, uint handleCount, IntPtr[] handles, out uint index);
}
