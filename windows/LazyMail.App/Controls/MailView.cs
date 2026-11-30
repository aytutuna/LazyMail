using System.Globalization;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Web.WebView2.Core;
using Windows.Storage.Streams;

namespace LazyMail;

// Shows one email as the top-level page of a web view of its own, with scripts off. The host
// serves the page from memory with a content policy, answers every request itself (only the
// images the person allowed go to the network) and meets every link as a navigation to
// /l/<n>, which it looks up in the email's own link list. The web view is as tall as the email,
// so a thread can stack several of them in one scroll viewer.
sealed class MailView : UserControl
{
    static int lastId;

    readonly WebView2 view = new();
    readonly RequestPolicy policy = RequestPolicy.ForMail();
    readonly StackPanel notice = new() { Orientation = Orientation.Horizontal, Spacing = 8, Margin = new Thickness(8, 4, 8, 4), Visibility = Visibility.Collapsed };
    readonly TextBlock noticeText = new() { VerticalAlignment = VerticalAlignment.Center };
    readonly List<(string Uri, RequestContext Context)> seen = [];
    readonly List<string> refused = [];
    MailContent? mail;
    Task? starting;
    Uri? expected;
    string page = "";
    bool imagesAllowed;
    double zoom = 1;
    double width;

    public MailView()
    {
        var allow = new Button { Content = Strings.Get("MailAllowImages") };
        AutomationProperties.SetName(allow, Strings.Get("MailAllowImages"));
        allow.Click += (_, _) => AllowImages();
        notice.Children.Add(noticeText);
        notice.Children.Add(allow);
        AutomationProperties.SetName(view, Strings.Get("MailViewName"));
        view.SizeChanged += (_, e) =>
        {
            if (e.NewSize.Width != width) Remeasure(e.NewSize.Width);
        };
        ActualThemeChanged += (_, _) => Refresh();
        Content = new StackPanel { Children = { notice, view } };
    }

    // The check shows the filter on a page that has no policy header of its own.
    internal bool OmitPolicyHeader { get; set; }

    // What the filter was asked for, for tests.
    internal IReadOnlyList<(string Uri, RequestContext Context)> Seen => seen;

    // Addresses the view was asked to open and dropped, for tests.
    internal IReadOnlyList<string> Refused => refused;

    internal CoreWebView2? Core => view.CoreWebView2;

    internal bool NoticeShown => notice.Visibility == Visibility.Visible;

    public double ContentHeight => view.Height;

    public double Zoom
    {
        get => zoom;
        set
        {
            zoom = value;
            Refresh();
        }
    }

    // Web addresses and mailto: addresses the person followed; every other scheme is dropped here.
    public event Action<LinkDecision>? LinkRequested;

    public async Task Show(MailContent content)
    {
        mail = content;
        imagesAllowed = false;
        noticeText.Text = string.Format(Strings.Get("MailImagesBlocked"), content.RemoteImages);
        notice.Visibility = content.RemoteImages > 0 ? Visibility.Visible : Visibility.Collapsed;
        await Render();
    }

    // The email loads again with the sources of its remote images in the policy.
    public void AllowImages()
    {
        if (mail is null) return;
        imagesAllowed = true;
        notice.Visibility = Visibility.Collapsed;
        Refresh();
    }

    async void Refresh()
    {
        if (mail is not null) await Render();
    }

    async void Remeasure(double newWidth)
    {
        width = newWidth;
        if (mail is not null && view.CoreWebView2 is not null) await Measure();
    }

    async Task Render()
    {
        await (starting ??= Start());
        var web = view.CoreWebView2;
        expected = policy.Open(++lastId, imagesAllowed ? ImageUrls.Find(mail!.Html) : []);
        page = MailPage.Build(mail!, ActualTheme == ElementTheme.Dark, zoom);
        var done = new TaskCompletionSource();
        void Completed(CoreWebView2 _, CoreWebView2NavigationCompletedEventArgs e) => done.TrySetResult();
        web.NavigationCompleted += Completed;
        web.Navigate(expected.AbsoluteUri);
        await done.Task;
        web.NavigationCompleted -= Completed;
        await Measure();
    }

    async Task Measure()
    {
        var height = await view.CoreWebView2.ExecuteScriptAsync("document.documentElement.getBoundingClientRect().height");
        if (double.TryParse(height, NumberStyles.Float, CultureInfo.InvariantCulture, out var h)) view.Height = Math.Ceiling(h);
    }

    async Task Start()
    {
        if (!IsLoaded)
        {
            var loaded = new TaskCompletionSource();
            Loaded += (_, _) => loaded.TrySetResult();
            await loaded.Task;
        }
        // Its own in-memory profile, so no cookies or storage are shared with the app's view.
        var environment = await WebEnvironment.Get();
        var options = environment.CreateCoreWebView2ControllerOptions();
        options.ProfileName = "mail";
        options.IsInPrivateModeEnabled = true;
        await view.EnsureCoreWebView2Async(environment, options);

        var web = view.CoreWebView2;
        var settings = web.Settings;
        settings.IsScriptEnabled = false;
        settings.IsWebMessageEnabled = false;
        settings.AreDevToolsEnabled = false;
        settings.AreDefaultContextMenusEnabled = false;
        settings.AreBrowserAcceleratorKeysEnabled = false;
        // TODO: Ctrl+, does not reach the window while focus is in the web view; slice 8a.
        settings.IsStatusBarEnabled = false;
        settings.IsGeneralAutofillEnabled = false;
        settings.IsPasswordAutosaveEnabled = false;
        settings.IsZoomControlEnabled = false;
        // SmartScreen would send the address of every followed link to Microsoft.
        settings.IsReputationCheckingRequired = false;

        // The kinds overload is the one that also sees what frames inside the page ask for.
        web.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All, CoreWebView2WebResourceRequestSourceKinds.All);
        web.WebResourceRequested += OnRequest;
        web.NavigationStarting += (_, e) =>
        {
            if (Uri.TryCreate(e.Uri, UriKind.Absolute, out var target) && target == expected)
            {
                expected = null;
                return;
            }
            e.Cancel = true;
            Follow(e.Uri);
        };
        web.NewWindowRequested += (_, e) =>
        {
            e.Handled = true;
            Follow(e.Uri);
        };
        web.LaunchingExternalUriScheme += (_, e) =>
        {
            e.Cancel = true;
            Follow(e.Uri);
        };
    }

    void Follow(string address)
    {
        if (mail is null || !Uri.TryCreate(address, UriKind.Absolute, out var uri)
            || policy.LinkIndex(uri) is not int n || n >= mail.Links.Count)
        {
            refused.Add(address);
            return;
        }
        var decision = LinkPolicy.Decide(mail.Links[n]);
        if (decision.Kind == LinkKind.Refused) refused.Add(mail.Links[n]);
        else LinkRequested?.Invoke(decision);
    }

    async void OnRequest(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e)
    {
        var context = Enum.TryParse<RequestContext>(e.ResourceContext.ToString(), out var kind) ? kind : RequestContext.Other;
        seen.Add((e.Request.Uri, context));
        if (!Uri.TryCreate(e.Request.Uri, UriKind.Absolute, out var uri) || !policy.Permits(uri, context))
        {
            e.Response = sender.Environment.CreateWebResourceResponse(null, 403, "Blocked", "");
            return;
        }
        if (!policy.IsOwn(uri)) return;

        var deferral = e.GetDeferral();
        try
        {
            var stream = new InMemoryRandomAccessStream();
            await stream.WriteAsync(Encoding.UTF8.GetBytes(page).AsBuffer());
            stream.Seek(0);
            e.Response = sender.Environment.CreateWebResourceResponse(stream, 200, "OK", policy.Headers("text/html; charset=utf-8", !OmitPolicyHeader));
        }
        finally
        {
            deferral.Complete();
        }
    }
}
