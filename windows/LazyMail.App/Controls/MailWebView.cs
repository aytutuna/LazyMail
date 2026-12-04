using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Web.WebView2.Core;
using Windows.Storage.Streams;

namespace LazyMail;

// Hosts the web part's editor page. Everything the page asks for goes through the request
// policy, and its own files are answered here too, since a folder mapped to a virtual host is
// served without the filter or a policy header being involved. Emails are read in MailView.
sealed class MailWebView : UserControl
{
    static readonly Dictionary<string, string> ContentTypes = new()
    {
        [".html"] = "text/html; charset=utf-8",
        [".js"] = "text/javascript; charset=utf-8",
        [".css"] = "text/css; charset=utf-8",
    };

    readonly WebView2 view = new();
    readonly RequestPolicy policy = RequestPolicy.ForApp();
    readonly List<string> blocked = [];
    string contentFolder = "";
    bool started;

    readonly bool check;

    // Only the check keeps the list of what the filter refused.
    public MailWebView(bool check = false)
    {
        this.check = check;
        Content = view;
    }

    // The requests the filter refused, for the check.
    public IReadOnlyList<string> Blocked => blocked;

    internal CoreWebView2? Core => view.CoreWebView2;

    public event Action<string>? MessageReceived;
    public event Action? PageLoaded;

    // Files dropped on the page, by path: the page cannot read them, but WebView2 hands the host the files.
    public event Action<IReadOnlyList<string>>? FilesDropped;

    public async Task Start(string folder)
    {
        if (started) return;
        started = true;
        contentFolder = Path.GetFullPath(folder);
        await view.EnsureCoreWebView2Async(await WebEnvironment.Get());
        var web = view.CoreWebView2;
        web.Settings.AreDevToolsEnabled = false;
        web.Settings.AreDefaultContextMenusEnabled = false;
        web.Settings.AreBrowserAcceleratorKeysEnabled = false;
        // TODO: Ctrl+, does not reach the window while focus is in the web view; slice 8a.
        web.Settings.IsStatusBarEnabled = false;
        web.Settings.IsGeneralAutofillEnabled = false;
        web.Settings.IsPasswordAutosaveEnabled = false;

        // The kinds overload is the one that also sees what frames inside the page ask for.
        web.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All, CoreWebView2WebResourceRequestSourceKinds.All);
        web.WebResourceRequested += OnRequest;
        web.NavigationStarting += (_, e) =>
        {
            if (!Uri.TryCreate(e.Uri, UriKind.Absolute, out var target) || !policy.IsOwn(target)) e.Cancel = true;
        };
        web.FrameNavigationStarting += (_, e) => e.Cancel = true;
        web.NewWindowRequested += (_, e) => e.Handled = true;
        web.WebMessageReceived += (_, e) =>
        {
            if (!policy.AcceptsMessage(e.Source)) return;
            var files = (e.AdditionalObjects ?? []).OfType<CoreWebView2File>().Select(f => f.Path).ToList();
            if (files.Count > 0) FilesDropped?.Invoke(files);
            MessageReceived?.Invoke(e.WebMessageAsJson);
        };
        web.NavigationCompleted += (_, _) => PageLoaded?.Invoke();
    }

    public void Show(string page) =>
        view.CoreWebView2.Navigate($"https://{RequestPolicy.AppHost}/{page}");

    public void Post(string json) => view.CoreWebView2.PostWebMessageAsJson(json);

    async void OnRequest(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e)
    {
        var context = Enum.TryParse<RequestContext>(e.ResourceContext.ToString(), out var kind) ? kind : RequestContext.Other;
        if (!Uri.TryCreate(e.Request.Uri, UriKind.Absolute, out var uri) || !policy.Permits(uri, context))
        {
            if (check) blocked.Add(e.Request.Uri);
            e.Response = sender.Environment.CreateWebResourceResponse(null, 403, "Blocked", "");
            return;
        }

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

        var stream = new InMemoryRandomAccessStream();
        await stream.WriteAsync(File.ReadAllBytes(path).AsBuffer());
        stream.Seek(0);
        return web.Environment.CreateWebResourceResponse(stream, 200, "OK", policy.Headers(type));
    }
}
