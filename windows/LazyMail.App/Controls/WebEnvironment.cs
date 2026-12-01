using Microsoft.Web.WebView2.Core;

namespace LazyMail;

// One environment for every web view of the app: WebView2 refuses a second environment over the
// same user data folder when its options differ from the first.
static class WebEnvironment
{
    static Task<CoreWebView2Environment>? environment;

    public static Task<CoreWebView2Environment> Get() => environment ??= CoreWebView2Environment.CreateAsync().AsTask();
}
