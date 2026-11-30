using System.Globalization;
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
// /l/<document>/<n>, which it looks up in the email's own link list. The web view is as tall as the email,
// so a thread can stack several of them in one scroll viewer.
sealed class MailView : UserControl
{
    // How long the page may take to answer a measurement before the render counts as failed.
    static readonly TimeSpan MeasureTimeout = TimeSpan.FromSeconds(10);

    static int lastId;
    static int lastView;

    readonly WebView2 view = new();
    readonly RequestPolicy policy = RequestPolicy.ForMail();
    readonly StackPanel notice = new() { Orientation = Orientation.Horizontal, Spacing = 8, Margin = new Thickness(8, 4, 8, 4), Visibility = Visibility.Collapsed };
    readonly TextBlock noticeText = new() { VerticalAlignment = VerticalAlignment.Center };
    readonly Expander links = new() { Visibility = Visibility.Collapsed, HorizontalAlignment = HorizontalAlignment.Stretch, Margin = new Thickness(8, 0, 8, 4) };
    readonly StackPanel linkRows = new() { Spacing = 6 };
    readonly Button allow = new() { Content = Strings.Get("MailAllowImages") };
    readonly bool check;
    readonly string profile = "mail-" + ++lastView;
    Task wiping = Task.CompletedTask;
    readonly List<(string Uri, RequestContext Context)> seen = [];
    readonly List<string> refused = [];
    MailContent? mail;
    Task? starting;
    Uri? expected;
    ulong navigation;
    TaskCompletionSource<bool>? loaded;
    TaskCompletionSource failure = new();
    bool failedNotice;
    int renders;
    Task rendering = Task.CompletedTask;
    string page = "";
    bool imagesAllowed;
    double zoom = 1;
    double width;

    // Only the check keeps the lists of requests and addresses, and may leave the policy header out.
    public MailView(bool check = false)
    {
        this.check = check;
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
        links.Content = linkRows;
        Content = new StackPanel { Children = { notice, links, view } };
    }

    // The check shows the filter on a page that has no policy header of its own.
    internal bool OmitPolicyHeader { get; set; }

    // What the filter was asked for, for the check.
    internal IReadOnlyList<(string Uri, RequestContext Context)> Seen => seen;

    // Addresses the view was asked to open and dropped, for the check.
    internal IReadOnlyList<string> Refused => refused;

    // The check holds the answer for the email's page until this completes, to keep a render waiting.
    internal Task? PageHold { get; set; }

    // The check runs this between the page loading and the measuring, to let a process die there.
    internal Func<Task>? BeforeMeasure { get; set; }

    // The check runs this once the email is the view's but the policy still holds the one before it.
    internal Func<Task>? BeforeOpen { get; set; }

    internal CoreWebView2? Core => view.CoreWebView2;

    internal string NoticeText => noticeText.Text;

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
        failedNotice = false;
        ShowNotice();
        ShowLinks(content.Links);
        await Render();
    }

    // The real address of every link, shown before any is followed.
    void ShowLinks(IReadOnlyList<MailLink> list)
    {
        linkRows.Children.Clear();
        foreach (var link in list)
        {
            var row = new StackPanel();
            row.Children.Add(new TextBlock { Text = link.Text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true });
            row.Children.Add(new TextBlock { Text = link.Address, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true, Opacity = 0.7 });
            if (link.Mismatch)
                row.Children.Add(new TextBlock { Text = Strings.Get("MailLinkMismatch"), TextWrapping = TextWrapping.Wrap, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold });
            linkRows.Children.Add(row);
        }
        var header = string.Format(Strings.Get("MailLinks"), list.Count);
        links.Header = header;
        AutomationProperties.SetName(links, header);
        links.Visibility = list.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    // The email loads again with the sources of its remote images in the policy.
    public void AllowImages()
    {
        if (mail is null) return;
        imagesAllowed = true;
        ShowNotice();
        Refresh();
    }

    async void Refresh()
    {
        try
        {
            if (mail is not null) await Render();
        }
        catch (Exception)
        {
            ShowFailure();
        }
    }

    async void Remeasure(double newWidth)
    {
        width = newWidth;
        try
        {
            if (mail is not null && view.CoreWebView2 is not null) await Measure(failure.Task);
        }
        catch (Exception)
        {
            ShowFailure();
        }
    }

    // Only the latest render loads and measures; one that is overtaken waits for it, so the
    // caller that started it returns when the view shows the newest state. An overtaken render
    // resumes only after this method has stored the newest task, never inline inside it.
    Task Render() => rendering = Render(++renders);

    async Task Render(int version)
    {
        loaded?.TrySetResult(true);
        try
        {
            await (starting ??= Start());
        }
        catch (Exception)
        {
            starting = null;
            if (version == renders) ShowFailure();
            else await rendering;
            return;
        }
        if (version != renders)
        {
            await rendering;
            return;
        }
        try
        {
            var web = view.CoreWebView2;
            // Each email starts with nothing the one before it left in the profile: cookies, and cached
            // answers (an ETag a tracker set comes back as If-None-Match). The profile is this view's
            // own, so the views of a thread, which load at the same time, never wipe one another
            // mid-load; only the renders of this view do, one after the other.
            await (wiping = Wipe(wiping, web));
            if (check && BeforeOpen is { } open) await open();
            if (version != renders)
            {
                await rendering;
                return;
            }
            var document = ++lastId;
            expected = policy.Open(document, imagesAllowed ? ImageUrls.Find(mail!.Html) : []);
            page = MailPage.Build(mail!, ActualTheme == ElementTheme.Dark, zoom, document);
            // An id of 0 is never a navigation's, so a late event of an earlier one cannot match.
            navigation = 0;
            var done = loaded = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            var died = failure = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            web.Navigate(expected.AbsoluteUri);
            var ok = await done.Task;
            if (version != renders)
            {
                await rendering;
                return;
            }
            if (!ok)
            {
                Fail();
                return;
            }
            if (check && BeforeMeasure is { } measure) await measure();
            await Measure(died.Task);
            failedNotice = false;
            ShowNotice();
        }
        catch (Exception)
        {
            if (version == renders) Fail();
        }
    }

    static async Task Wipe(Task before, CoreWebView2 web)
    {
        try
        {
            await before;
        }
        catch (Exception)
        {
            // Its own render reported it.
        }
        await web.Profile.ClearBrowsingDataAsync(CoreWebView2BrowsingDataKinds.Cookies | CoreWebView2BrowsingDataKinds.DiskCache);
    }

    // The notice above the email: the failure, or how many images were left out.
    void ShowNotice()
    {
        if (failedNotice)
        {
            noticeText.Text = Strings.Get("MailViewFailed");
            allow.Visibility = Visibility.Collapsed;
            notice.Visibility = Visibility.Visible;
            return;
        }
        var remote = mail?.RemoteImages ?? 0;
        noticeText.Text = string.Format(Strings.Get("MailImagesBlocked"), remote);
        allow.Visibility = Visibility.Visible;
        notice.Visibility = remote > 0 && !imagesAllowed ? Visibility.Visible : Visibility.Collapsed;
    }

    void ShowFailure()
    {
        failedNotice = true;
        ShowNotice();
    }

    // The view shows nothing rather than the email before, whose links are no longer the list's.
    void Fail()
    {
        ShowFailure();
        try
        {
            expected = new Uri("about:blank");
            navigation = 0;
            view.CoreWebView2.Navigate("about:blank");
        }
        catch (Exception)
        {
            // The web view is gone; the notice is all there is to show.
        }
    }

    // A page whose renderer died never answers the script, so the answer races the failure and a time limit.
    async Task Measure(Task died)
    {
        var script = view.CoreWebView2.ExecuteScriptAsync("document.documentElement.getBoundingClientRect().height").AsTask();
        if (await Task.WhenAny(script, died, Task.Delay(MeasureTimeout)) != script)
            throw new TimeoutException("The page did not answer.");
        var height = await script;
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
        // A profile of its own in memory, so nothing is shared with the app's view or another email view.
        var environment = await WebEnvironment.Get();
        var options = environment.CreateCoreWebView2ControllerOptions();
        options.ProfileName = profile;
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
        web.NavigationCompleted += (_, e) =>
        {
            if (e.NavigationId == navigation) loaded?.TrySetResult(e.IsSuccess);
        };
        // The other kinds (a GPU or utility process) leave the page working.
        // TODO: after BrowserProcessExited the environment is gone and the view stays failed; slice 4a recreates it.
        web.ProcessFailed += (_, e) =>
        {
            if (e.ProcessFailedKind is not (CoreWebView2ProcessFailedKind.RenderProcessExited
                or CoreWebView2ProcessFailedKind.RenderProcessUnresponsive or CoreWebView2ProcessFailedKind.BrowserProcessExited))
                return;
            failure.TrySetResult();
            loaded?.TrySetResult(false);
            ShowFailure();
        };
        web.NavigationStarting += (_, e) =>
        {
            if (Uri.TryCreate(e.Uri, UriKind.Absolute, out var target) && target == expected)
            {
                expected = null;
                navigation = e.NavigationId;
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
        // A click in the email that is leaving must not be read against the list of the one arriving.
        if (mail is null || !rendering.IsCompleted || !Uri.TryCreate(address, UriKind.Absolute, out var uri)
            || policy.LinkIndex(uri) is not int n || n >= mail.Links.Count)
        {
            if (check) refused.Add(address);
            return;
        }
        var decision = LinkPolicy.Decide(mail.Links[n].Address);
        if (decision.Kind == LinkKind.Refused)
        {
            if (check) refused.Add(mail.Links[n].Address);
        }
        else LinkRequested?.Invoke(decision);
    }

    void OnRequest(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e)
    {
        var context = Enum.TryParse<RequestContext>(e.ResourceContext.ToString(), out var kind) ? kind : RequestContext.Other;
        if (check) seen.Add((e.Request.Uri, context));
        if (!Uri.TryCreate(e.Request.Uri, UriKind.Absolute, out var uri) || !policy.Permits(uri, context))
        {
            Respond(sender, e, null, 403, "Blocked");
            return;
        }
        if (!policy.IsOwn(uri)) return;

        // The page is in memory, so the answer is given before the handler returns: nothing waits
        // while the view can be closed or its process lost. Only the check holds an answer back.
        if (check && PageHold is { } hold)
        {
            Held(sender, e, e.GetDeferral(), hold);
            return;
        }
        AnswerPage(sender, e);
    }

    async void Held(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e, Windows.Foundation.Deferral deferral, Task hold)
    {
        try
        {
            await hold;
            AnswerPage(sender, e);
        }
        catch (Exception)
        {
            // The hold failed; the page gets no answer of its own.
        }
        finally
        {
            Complete(deferral);
        }
    }

    void AnswerPage(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e)
    {
        try
        {
            var stream = new MemoryStream(Encoding.UTF8.GetBytes(page)).AsRandomAccessStream();
            e.Response = sender.Environment.CreateWebResourceResponse(stream, 200, "OK", policy.Headers("text/html; charset=utf-8", !(check && OmitPolicyHeader)));
        }
        catch (Exception)
        {
            Respond(sender, e, null, 500, "Internal Server Error");
        }
    }

    // Once the web view is closed or its browser process is gone, setting a response throws; there is nobody left to answer.
    static void Respond(CoreWebView2 sender, CoreWebView2WebResourceRequestedEventArgs e, IRandomAccessStream? body, int status, string reason)
    {
        try
        {
            e.Response = sender.Environment.CreateWebResourceResponse(body, status, reason, "");
        }
        catch (Exception)
        {
        }
    }

    static void Complete(Windows.Foundation.Deferral deferral)
    {
        try
        {
            deferral.Complete();
        }
        catch (Exception)
        {
        }
    }
}
