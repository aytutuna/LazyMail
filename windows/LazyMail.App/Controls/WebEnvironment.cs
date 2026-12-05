using Microsoft.Web.WebView2.Core;

namespace LazyMail;

// One environment for every web view of the app: WebView2 refuses a second environment over the
// same user data folder when its options differ from the first.
static class WebEnvironment
{
    static Task<CoreWebView2Environment>? environment;

    public static Task<CoreWebView2Environment> Get() => environment ??= Create();

    static Task<CoreWebView2Environment> Create()
    {
#if FIXTURE
        // The UI test serves the demo mails' pictures from a listener on this PC under a public-looking
        // name with a certificate of its own; only the fixture build maps and trusts it.
        if (Environment.GetEnvironmentVariable("ALAZY_FIXTURE_IMAGE_HOST") is { Length: > 0 } host)
        {
            var options = new CoreWebView2EnvironmentOptions { AdditionalBrowserArguments = $"--host-resolver-rules=\"MAP {host} 127.0.0.1\" --ignore-certificate-errors" };
            return CoreWebView2Environment.CreateWithOptionsAsync(null, null, options).AsTask();
        }
#endif
        return CoreWebView2Environment.CreateAsync().AsTask();
    }

    // After the browser process has exited the environment is useless; the next Get makes a new
    // one. A view that still holds the old one cannot undo a new one made since.
    public static void Reset(Task<CoreWebView2Environment> dead)
    {
        if (environment == dead) environment = null;
    }
}
