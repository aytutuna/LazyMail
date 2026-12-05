using System.Runtime.InteropServices;
using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;

namespace LazyMail;

// Windows toasts for what Alerts reports. They are a courtesy: when Windows will not register the app
// for them, the app carries on without.
static class Toasts
{
    static bool ready;

    public static void Start(Action clicked)
    {
        try
        {
            AppNotificationManager.Default.NotificationInvoked += (_, _) => clicked();
            AppNotificationManager.Default.Register();
            ready = true;
        }
        catch (COMException)
        {
        }
    }

    public static void Stop()
    {
        if (!ready) return;
        ready = false;
        AppNotificationManager.Default.Unregister();
    }

    public static void Show(Alert alert)
    {
        switch (alert)
        {
            case Alert.NewMail m:
                Show(Strings.Get("AppName"), m.Count == 1
                    ? string.Format(Strings.Get("ToastNewMailOne"), m.Address)
                    : string.Format(Strings.Get("ToastNewMailMany"), m.Count, m.Address));
                break;
            case Alert.RuleMatched r:
                Show(r.Rule, string.Format(Strings.Get("ToastRuleMail"), r.From, r.Subject));
                break;
            case Alert.SignInNeeded n:
                Show(Strings.Get("SignInTitle"), string.Format(Strings.Get("SignInMessage"), n.Address, n.Reason));
                break;
        }
    }

    public static bool Show(string title, string text)
    {
        if (!ready) return false;
        try
        {
            AppNotificationManager.Default.Show(new AppNotificationBuilder().AddText(title).AddText(text).BuildNotification());
            return true;
        }
        catch (COMException)
        {
            return false;
        }
    }
}
