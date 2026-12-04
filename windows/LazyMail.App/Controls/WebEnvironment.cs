using Microsoft.Web.WebView2.Core;

namespace LazyMail;

// One environment for every web view of the app: WebView2 refuses a second environment over the
// same user data folder when its options differ from the first.
static class WebEnvironment
{
    static Task<CoreWebView2Environment>? environment;

    public static Task<CoreWebView2Environment> Get() => environment ??= CoreWebView2Environment.CreateAsync().AsTask();

    // After the browser process has exited the environment is useless; the next Get makes a new
    // one. A view that still holds the old one cannot undo a new one made since.
    public static void Reset(Task<CoreWebView2Environment> dead)
    {
        if (environment == dead) environment = null;
    }
}
