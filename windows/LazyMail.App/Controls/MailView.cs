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

    // Profile names are reused: an in-private profile cannot be deleted, and every render wipes
    // the cookies and cache of the one it uses, so a name that is handed on carries nothing over.
    static readonly Stack<string> freeProfiles = [];
    static int profilesMade;

    WebView2 view = new();
    readonly RequestPolicy policy = RequestPolicy.ForMail();
    readonly StackPanel notice = new() { Spacing = 4, Margin = new Thickness(8, 4, 8, 4), Visibility = Visibility.Collapsed };
    readonly StackPanel imagesRow = new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    readonly TextBlock noticeText = new() { VerticalAlignment = VerticalAlignment.Center };
    readonly Button allow = new() { Content = Strings.Get("MailAllowImages") };
    readonly TextBlock trackerText = new() { Visibility = Visibility.Collapsed };
    readonly Expander links = new() { Visibility = Visibility.Collapsed, HorizontalAlignment = HorizontalAlignment.Stretch, Margin = new Thickness(8, 0, 8, 4) };
    readonly StackPanel linkRows = new() { Spacing = 6 };
    readonly bool check;
    string? profile;
    Task<CoreWebView2Environment>? environmentUsed;
    bool closed;
    bool browserGone;
    bool shown;
    readonly TaskCompletionSource appeared = new(TaskCreationOptions.RunContinuationsAsynchronously);
    readonly TaskCompletionSource gone = new(TaskCreationOptions.RunContinuationsAsynchronously);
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
    bool allowFailed;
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
        // The check runs without the app's styles.
        if (Application.Current.Resources.TryGetValue("AlazyQuietButton", out var quiet) && quiet is Style style) allow.Style = style;
        AutomationProperties.SetName(allow, Strings.Get("MailAllowImages"));
        AutomationProperties.SetAutomationId(allow, "AllowImages");
        AutomationProperties.SetAutomationId(trackerText, "TrackersRemoved");
        allow.Click += async (_, _) => await AllowFromCore();
        imagesRow.Children.Add(noticeText);
        imagesRow.Children.Add(allow);
        notice.Children.Add(imagesRow);
        notice.Children.Add(trackerText);
        HookView();
        ActualThemeChanged += (_, _) => Refresh();
        // A view that leaves the tree gives its browser process back; it is not shown again.
        Unloaded += (_, _) => Close();
        links.Content = linkRows;
        Content = new StackPanel { Children = { notice, links, view } };
    }

    void HookView()
    {
        AutomationProperties.SetName(view, Strings.Get("MailViewName"));
        view.PointerWheelChanged += (_, e) => ScrollOuter(e);
        view.SizeChanged += (_, e) =>
        {
            if (e.NewSize.Width != width) Remeasure(e.NewSize.Width);
        };
    }

    // The web view is as tall as its email, so the page never scrolls and the wheel would stop here.
    // It goes to the scroll viewer that holds the view.
    void ScrollOuter(Microsoft.UI.Xaml.Input.PointerRoutedEventArgs e)
    {
        for (DependencyObject? at = this; at is not null; at = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetParent(at))
        {
            if (at is not ScrollViewer scroller) continue;
            var props = e.GetCurrentPoint(this).Properties;
            // A sideways wheel is left for the email's own view.
            if (props.IsHorizontalMouseWheel) return;
            scroller.ChangeView(null, scroller.VerticalOffset - props.MouseWheelDelta, null, true);
            e.Handled = true;
            return;
        }
    }

    // Ends the view for good: a render that is waiting for the page is completed as failed, the
    // web view is closed and its profile name goes back to the pool.
    public void Close()
    {
        if (closed) return;
        closed = true;
        renders++;
        loaded?.TrySetResult(false);
        failure.TrySetResult();
        appeared.TrySetResult();
        gone.TrySetResult();
        Release(view, true);
    }

    void Release(WebView2 old, bool keepProfile)
    {
        var name = keepProfile ? profile : null;
        var begun = starting;
        profile = null;
        starting = null;
        // A web view that is still being made is closed once that has ended, and only then is its
        // profile name free for another view.
        if (begun is { IsCompleted: false })
        {
            _ = CloseAfter(begun, old, name);
            return;
        }
        Free(old, name);
    }

    static async Task CloseAfter(Task begun, WebView2 old, string? name)
    {
        try
        {
            await begun;
        }
        catch (Exception)
        {
            // It failed or was cut short; there is nothing more to set up either way.
        }
        Free(old, name);
    }

    static void Free(WebView2 old, string? name)
    {
        try
        {
            old.Close();
        }
        catch (Exception)
        {
            // Already gone with its browser process.
        }
        if (name is not null) lock (freeProfiles) freeProfiles.Push(name);
    }

    // A browser process that has exited takes the environment and every view made from it along.
    // The next email gets a new environment and a new web view.
    void Recover()
    {
        if (environmentUsed is not null) WebEnvironment.Reset(environmentUsed);
        var old = view;
        var panel = (StackPanel)Content;
        view = new WebView2();
        HookView();
        panel.Children[panel.Children.IndexOf(old)] = view;
        Release(old, false);
        browserGone = false;
        shown = false;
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
        allowFailed = false;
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

    // Asks the core for the email with its remote images kept, once the person pressed Allow.
    public Func<Task<MailContent>>? AllowedContent { get; set; }

    async Task AllowFromCore()
    {
        if (mail is null || AllowedContent is null) return;
        var shownMail = mail;
        try
        {
            var allowedMail = await AllowedContent();
            // Another email was shown, or the view was closed, while the core was answering.
            if (closed || !ReferenceEquals(mail, shownMail)) return;
            mail = allowedMail;
            allowFailed = false;
            ShowLinks(allowedMail.Links);
            AllowImages();
        }
        catch (Exception)
        {
            // The email on screen is still fine; only the images could not be fetched, so the button stays.
            if (closed || !ReferenceEquals(mail, shownMail)) return;
            allowFailed = true;
            ShowNotice();
        }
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
        if (closed) return;
        if (browserGone) Recover();
        try
        {
            // A web view that is closed while its controller is being made may never finish it.
            var start = starting ??= Start();
            if (await Task.WhenAny(start, gone.Task) != start) return;
            await start;
        }
        catch (Exception)
        {
            starting = null;
            if (closed) return;
            if (version == renders) ShowFailure();
            else await rendering;
            return;
        }
        if (closed) return;
        if (version != renders)
        {
            await rendering;
            return;
        }
        try
        {
            var web = view.CoreWebView2;
            await Blank(web);
            if (closed) return;
            // Each email starts with nothing the one before it left in the profile: cookies, and cached
            // answers (an ETag a tracker set comes back as If-None-Match). The profile is this view's
            // own, so the views of a thread, which load at the same time, never wipe one another
            // mid-load; only the renders of this view do, one after the other.
            var wipe = wiping = Wipe(wiping, web);
            // The wipe of a web view that is closed under it may never answer.
            if (await Task.WhenAny(wipe, gone.Task) != wipe) return;
            await wipe;
            if (check && BeforeOpen is { } open) await open();
            if (closed) return;
            if (version != renders)
            {
                await rendering;
                return;
            }
            var document = ++lastId;
            var address = imagesAllowed
                ? policy.Open(document, mail!.ImageAddresses ?? [], mail.BlockLate)
                : policy.Open(document, []);
            page = MailPage.Build(mail!, ActualTheme == ElementTheme.Dark, zoom, document);
            var died = failure = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            // An id of 0 is never a navigation's, so a late event of an earlier one cannot match.
            navigation = 0;
            var done = loaded = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            expected = address;
            web.Navigate(address.AbsoluteUri);
            var ok = await done.Task;
            if (closed) return;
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
            shown = true;
            if (check && BeforeMeasure is { } measure) await measure();
            await Measure(died.Task);
            failedNotice = false;
            ShowNotice();
        }
        catch (Exception)
        {
            if (closed) return;
            if (version == renders) Fail();
        }
    }

    // The email that was shown is replaced by an empty page and its requests stopped before the
    // profile is wiped, so an image answer that is still on its way cannot arrive after the wipe.
    async Task Blank(CoreWebView2 web)
    {
        if (!shown) return;
        shown = false;
        web.Stop();
        expected = new Uri("about:blank");
        navigation = 0;
        var done = loaded = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        web.Navigate("about:blank");
        await Task.WhenAny(done.Task, Task.Delay(TimeSpan.FromSeconds(2)));
        expected = null;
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

    // The notice above the email: the failure, or the images left out with the button that allows
    // them, and the tracking pixels taken out.
    void ShowNotice()
    {
        if (failedNotice)
        {
            noticeText.Text = Strings.Get("MailViewFailed");
            noticeText.Visibility = Visibility.Visible;
            allow.Visibility = Visibility.Collapsed;
            trackerText.Visibility = Visibility.Collapsed;
            notice.Visibility = Visibility.Visible;
            return;
        }
        var hidden = (mail?.RemoteImages ?? 0) > 0 && !imagesAllowed;
        noticeText.Text = Strings.Get(allowFailed ? "MailImagesNotLoaded" : "MailImagesHidden");
        noticeText.Visibility = allow.Visibility = hidden ? Visibility.Visible : Visibility.Collapsed;
        var trackers = mail?.Trackers ?? 0;
        trackerText.Text = string.Format(Strings.Get(trackers == 1 ? "MailTrackerRemoved" : "MailTrackersRemoved"), trackers);
        trackerText.Visibility = trackers > 0 ? Visibility.Visible : Visibility.Collapsed;
        notice.Visibility = hidden || trackers > 0 ? Visibility.Visible : Visibility.Collapsed;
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
        var script = view.CoreWebView2.ExecuteScriptAsync("Math.max(document.documentElement.getBoundingClientRect().height, document.body ? document.body.scrollHeight : 0)").AsTask();
        if (await Task.WhenAny(script, died, Task.Delay(MeasureTimeout)) != script)
            throw new TimeoutException("The page did not answer.");
        var height = await script;
        if (double.TryParse(height, NumberStyles.Float, CultureInfo.InvariantCulture, out var h)) view.Height = Math.Ceiling(h);
    }

    async Task Start()
    {
        if (!IsLoaded)
        {
            Loaded += (_, _) => appeared.TrySetResult();
            await appeared.Task;
            // Closed before it was ever shown: there is no web view to set up.
            if (closed) throw new ObjectDisposedException(nameof(MailView));
        }
        // A profile of its own in memory, so nothing is shared with the app's view or another email view.
        var used = environmentUsed = WebEnvironment.Get();
        var environment = await used;
        // Closed while the environment was starting: a name taken now would never go back to the pool.
        if (closed) throw new ObjectDisposedException(nameof(MailView));
        var options = environment.CreateCoreWebView2ControllerOptions();
        options.ProfileName = profile ??= TakeProfile();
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
            if (e.NavigationId != navigation) return;
            policy.PageLoaded();
            loaded?.TrySetResult(e.IsSuccess);
        };
        // The other kinds (a GPU or utility process) leave the page working.
        web.ProcessFailed += (_, e) =>
        {
            if (e.ProcessFailedKind is not (CoreWebView2ProcessFailedKind.RenderProcessExited
                or CoreWebView2ProcessFailedKind.RenderProcessUnresponsive or CoreWebView2ProcessFailedKind.BrowserProcessExited))
                return;
            if (e.ProcessFailedKind == CoreWebView2ProcessFailedKind.BrowserProcessExited)
            {
                browserGone = true;
                // Views made from now on, in the same thread or another, must not get the dead one.
                if (environmentUsed is not null) WebEnvironment.Reset(environmentUsed);
            }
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

    static string TakeProfile()
    {
        lock (freeProfiles) return freeProfiles.Count > 0 ? freeProfiles.Pop() : "mail-" + ++profilesMade;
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
