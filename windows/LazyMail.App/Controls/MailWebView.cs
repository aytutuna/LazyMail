using System.Runtime.InteropServices.WindowsRuntime;
using System.Text;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Web.WebView2.Core;
using Windows.Storage.Streams;

namespace LazyMail;

// Hosts the web part. Everything the page asks for goes through the request policy, the
// sandboxed email frame included, and every link goes to the host to decide. The page's own
// files are answered here too, since a folder mapped to a virtual host is served without
// the filter or a policy header being involved.
sealed class MailWebView : UserControl
{
    static readonly Dictionary<string, string> ContentTypes = new()
    {
        [".html"] = "text/html; charset=utf-8",
        [".js"] = "text/javascript; charset=utf-8",
        [".css"] = "text/css; charset=utf-8",
    };

    readonly WebView2 view = new();
    readonly RequestPolicy policy = new();
    readonly List<string> blocked = [];
    string contentFolder = "";
    bool started;

    public MailWebView() => Content = view;

    // The requests the filter refused, for tests.
    public IReadOnlyList<string> Blocked => blocked;

    public event Action<LinkDecision>? LinkRequested;
    public event Action<string>? MessageReceived;
    public event Action? PageLoaded;

    public async Task Start(string folder)
    {
        if (started) return;
        started = true;
        contentFolder = Path.GetFullPath(folder);
        await view.EnsureCoreWebView2Async();
        var web = view.CoreWebView2;
        web.Settings.AreDevToolsEnabled = false;
        web.Settings.AreDefaultContextMenusEnabled = false;
        web.Settings.AreBrowserAcceleratorKeysEnabled = false;
        // TODO: Ctrl+, does not reach the window while focus is in the web view; slice 8a.
        web.Settings.IsStatusBarEnabled = false;
        web.Settings.IsGeneralAutofillEnabled = false;
        web.Settings.IsPasswordAutosaveEnabled = false;

        // The kinds overload is the one that also sees what the frames inside the page ask for.
        web.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All, CoreWebView2WebResourceRequestSourceKinds.All);
        web.WebResourceRequested += OnRequest;
        web.NavigationStarting += (_, e) =>
        {
            if (!Uri.TryCreate(e.Uri, UriKind.Absolute, out var target) || !policy.IsOwn(target))
            {
                e.Cancel = true;
                LinkRequested?.Invoke(LinkPolicy.Decide(e.Uri));
            }
        };
        web.FrameNavigationStarting += (_, e) =>
        {
            if (e.Uri == "about:srcdoc") return;
            e.Cancel = true;
            LinkRequested?.Invoke(LinkPolicy.Decide(e.Uri));
        };
        web.NewWindowRequested += (_, e) =>
        {
            e.Handled = true;
            LinkRequested?.Invoke(LinkPolicy.Decide(e.Uri));
        };
        web.WebMessageReceived += (_, e) =>
        {
            if (!policy.AcceptsMessage(e.Source)) return;
            MessageReceived?.Invoke(e.WebMessageAsJson);
        };
        web.NavigationCompleted += (_, _) => PageLoaded?.Invoke();
    }

    // The sources are the remote images the person allowed for what is shown now.
    public void Show(string page, IEnumerable<string> allowedImages)
    {
        policy.Allow(allowedImages);
        view.CoreWebView2.Navigate($"https://{RequestPolicy.VirtualHost}/{page}");
    }

    public void Post(string json) => view.CoreWebView2.PostWebMessageAsJson(json);

    async void OnRequest(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e)
    {
        var context = Enum.TryParse<RequestContext>(e.ResourceContext.ToString(), out var kind) ? kind : RequestContext.Other;
        if (!Uri.TryCreate(e.Request.Uri, UriKind.Absolute, out var uri) || !policy.Permits(uri, context))
        {
            blocked.Add(e.Request.Uri);
            e.Response = sender.Environment.CreateWebResourceResponse(null, 403, "Blocked", "");
            return;
        }
        if (!policy.IsOwn(uri)) return;

        var deferral = e.GetDeferral();
        try
        {
            e.Response = await OwnFile(sender, uri);
        }
        catch (Exception)
        {
            e.Response = sender.Environment.CreateWebResourceResponse(null, 500, "Internal Server Error", "");
        }
        finally
        {
            deferral.Complete();
        }
    }

    async Task<CoreWebView2WebResourceResponse> OwnFile(CoreWebView2 web, Uri uri)
    {
        var path = Path.GetFullPath(Path.Combine(contentFolder, Uri.UnescapeDataString(uri.AbsolutePath.TrimStart('/'))));
        if (!path.StartsWith(contentFolder + Path.DirectorySeparatorChar) || !File.Exists(path)
            || !ContentTypes.TryGetValue(Path.GetExtension(path), out var type))
            return web.Environment.CreateWebResourceResponse(null, 404, "Not Found", "");

        var headers = new StringBuilder($"Content-Type: {type}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n");
        if (policy.IsViewer(uri)) headers.Append($"Content-Security-Policy: {policy.HeaderPolicy()}\r\n");
        var stream = new InMemoryRandomAccessStream();
        await stream.WriteAsync(File.ReadAllBytes(path).AsBuffer());
        stream.Seek(0);
        return web.Environment.CreateWebResourceResponse(stream, 200, "OK", headers.ToString());
    }
}
