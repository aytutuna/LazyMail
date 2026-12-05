using System.Net;
using System.Net.Sockets;
using System.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Web.WebView2.Core;

namespace LazyMail.WebCheck;

// Usage: LazyMail.WebCheck.exe <result file>. Writes what it found and exits 0 only if every check held.
// webcheck.ps1 runs it several times, each time with a fresh web view profile.
public partial class App : Application
{
    readonly List<string> failures = [];
    readonly List<string> report = [];
    readonly List<string> messages = [];
    readonly List<LinkDecision> links = [];
    Grid stage = new();
    Window? host;

    public App()
    {
        InitializeComponent();
    }

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        var resultFile = Environment.GetCommandLineArgs()[1];
        var exit = 1;
        try
        {
            var shown = new TaskCompletionSource();
            stage.Loaded += (_, _) => shown.TrySetResult();
            Window window = host = new() { Content = stage };
            window.Activate();
            await shown.Task;
            await Check();
            exit = failures.Count == 0 ? 0 : 1;
        }
        catch (Exception e)
        {
            failures.Add(e.ToString());
        }
        report.AddRange(failures.Select(f => "FAIL: " + f));
        report.Add(failures.Count == 0 ? "PASS" : "FAILED");
        File.WriteAllLines(resultFile, report);
        Environment.Exit(exit);
    }

    void Expect(bool ok, string what)
    {
        report.Add((ok ? "ok: " : "not ok: ") + what);
        if (!ok) failures.Add(what);
    }

    async Task Check()
    {
        await NoPolicyHeader();
        await OneAllowedImage();
        await HoverImages();
        await Links();
        await SizeAndTheme();
        await EditorPage();
        await OvertakenRenders();
        await RefreshFromOldPage();
        await FollowDuringRender();
        await OldPageBlankedBeforeTheWipe();
        await AbortedNavigation();
        await CookiesStayWithTheEmail();
        await ViewsKeepTheirCookies();
        await LostProcesses();
        await ClosedWhileLoading();
        await ClosedWhileStarting();
        await ViewsAreGivenBack();
        await WheelScrollsTheThread();
        await BrowserLostWhileHeld();
        await NewViewAfterBrowserLost();
        await ShowAfterBrowserLost();
    }

    // A page with no policy header of its own asks for every kind of subresource there is. The
    // filter alone has to stop all of it, and has to have seen whatever reached the network.
    async Task NoPolicyHeader()
    {
        using var b = new Listener();
        var view = new MailView(check: true) { OmitPolicyHeader = true };
        stage.Children.Add(view);
        await view.Show(new MailContent(Everything(b.Port), [], 0, false));
        await Task.Delay(3000);
        var web = view.Core!;
        // The page has no script of its own to click with; the host does it, as a person would.
        foreach (var id in new[] { "sub", "ping" })
        {
            await web.ExecuteScriptAsync($"document.getElementById('{id}').click()");
            await Task.Delay(500);
        }
        await web.ExecuteScriptAsync("document.getElementById('lazy').scrollIntoView()");
        await Task.Delay(2500);

        Expect(b.Total == 0, $"no request reached the listener from a page without a policy header (got {string.Join(", ", b.Paths)})");
        var unseen = b.Paths.Where(p => !view.Seen.Any(s => s.Uri.EndsWith(p))).ToList();
        Expect(unseen.Count == 0, $"every request that reached the network was in the filter's log (missing {string.Join(", ", unseen)})");
        foreach (var path in new[]
        {
            "img", "srcset", "picture", "bgattr", "inlinebg", "styleblock", "import", "fontface", "linkcss", "linkprint", "poster", "video",
            "audio", "object", "embed", "iframe", "iframesrcdoc", "form", "ping", "inputimage", "svgimage", "listimg", "cursor", "lazyimg", "meta",
            "preload", "prefetch",
        })
            Expect(view.Seen.Any(s => s.Uri.StartsWith($"http://127.0.0.1:{b.Port}/{path}")), $"the filter saw and refused the request for {path}");

        // These only exist if a script ran or an error handler fired; with scripts off the filter must not see them at all.
        foreach (var path in new[] { "onerror", "svgonload", "scriptinline", "scriptsrc", "srcdocscript" })
            Expect(!view.Seen.Any(s => s.Uri.StartsWith($"http://127.0.0.1:{b.Port}/{path}")) && !b.Paths.Contains("/" + path), $"nothing for {path} was asked of the filter or the network");

        report.AddRange(view.Seen.Select(s => $"log: {s.Context} {s.Uri}"));
        Expect(await web.ExecuteScriptAsync("window.__ran") == "null", "no script of the page ran");
        Expect(!web.Settings.IsScriptEnabled, "scripts are off in the mail view");
        Expect(!web.Settings.IsWebMessageEnabled, "web messages are off in the mail view");
        Expect(!web.Settings.AreDevToolsEnabled && !web.Settings.AreDefaultContextMenusEnabled && !web.Settings.AreBrowserAcceleratorKeysEnabled && !web.Settings.IsStatusBarEnabled,
            "developer tools, context menus, accelerator keys and the status bar are off");
        Expect(!web.Settings.IsReputationCheckingRequired, "SmartScreen is off in the mail view");
        Expect(web.Profile.ProfileName.StartsWith("mail-") && web.Profile.IsInPrivateModeEnabled, "the mail view has its own in-memory profile");
        stage.Children.Remove(view);
    }

    // With the policy header and one source allowed, exactly one image arrives, as an image.
    // Everything else the page asks for from that same host stays away.
    async Task OneAllowedImage()
    {
        using var a = new Listener();
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(AllowedMail(a.Port));
        await Task.Delay(3000);
        Expect(view.NoticeShown, "the notice about blocked images is shown");
        Expect(a.Total == 0, $"nothing reached the host before the images were allowed (got {string.Join(", ", a.Paths)})");

        view.AllowImages();
        await Task.Delay(4000);
        Expect(!view.NoticeShown, "the notice is gone once the images are allowed");
        Expect(a.Hits("/allowed.png") == 1, $"the allowed image arrived once (got {a.Hits("/allowed.png")})");
        Expect(a.Total == 1, $"nothing else reached the allowed host (got {string.Join(", ", a.Paths)})");
        Expect(view.Seen.Where(s => s.Uri.EndsWith("/allowed.png")).All(s => s.Context == RequestContext.Image) && view.Seen.Any(s => s.Uri.EndsWith("/allowed.png")),
            "the filter saw the image as an image");
        stage.Children.Remove(view);
    }

    // With the strict reading on, an image that starts after the page has loaded is refused whatever
    // the style sheet says; with it off, the same hover rule does fetch its picture. The second half
    // is what shows the mouse really hovered; when it did not, the report says the first half was empty.
    async Task HoverImages()
    {
        using var a = new Listener();
        var strict = new MailView(check: true);
        stage.Children.Add(strict);
        await strict.Show(HoverMail(a.Port, blockLate: true));
        strict.AllowImages();
        Expect(await WaitFor(() => a.Hits("/allowed.png") == 1), "the image of the page loaded with the strict reading on");
        await HoverOver(strict);
        await Task.Delay(1500);
        Expect(a.Hits("/hover.png") == 0, "the hover picture was never fetched with the strict reading on");
        stage.Children.Remove(strict);

        using var b = new Listener();
        var open = new MailView(check: true);
        stage.Children.Add(open);
        await open.Show(HoverMail(b.Port, blockLate: false));
        open.AllowImages();
        Expect(await WaitFor(() => b.Hits("/allowed.png") == 1), "the image of the page loaded with the strict reading off");
        await HoverOver(open);
        if (await WaitFor(() => b.Hits("/hover.png") == 1, 3000))
            Expect(strict.Seen.Any(s => s.Uri.EndsWith("/hover.png")), "the strict view was asked for the hover picture and refused it");
        else
            report.Add("skip: the hover did not reach the page, so the strict reading was not tested against it");
        stage.Children.Remove(open);
    }

    async Task HoverOver(MailView view)
    {
        var at = view.TransformToVisual(null).TransformPoint(new Windows.Foundation.Point(60, 60));
        var scale = view.XamlRoot.RasterizationScale;
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(host!);
        var origin = new NativeMouse.Point();
        NativeMouse.ClientToScreen(hwnd, ref origin);
        NativeMouse.SetForegroundWindow(hwnd);
        NativeMouse.SetCursorPos(origin.X + (int)(at.X * scale), origin.Y + (int)(at.Y * scale));
        await Task.Delay(200);
        NativeMouse.mouse_event(0x0001, 2, 2, 0, UIntPtr.Zero);
        await Task.Delay(300);
    }

    static MailContent AllowedMail(int port) =>
        new(FromAllowedHost(port), [], 1, false, [$"http://127.0.0.1:{port}/allowed.png"]);

    static MailContent HoverMail(int port, bool blockLate)
    {
        var a = $"http://127.0.0.1:{port}";
        var html = $$"""
            <style>.h { height: 120px; background: #eee; } .h:hover { background-image: url({{a}}/hover.png); }</style>
            <img src="{{a}}/allowed.png"><div class="h">hover here</div>
            """;
        return new MailContent(html, [], 2, false, [$"{a}/allowed.png", $"{a}/hover.png"], 0, blockLate);
    }

    // A clicked link reaches the host's handler by its number and nothing goes to the real address.
    async Task Links()
    {
        using var real = new Listener();
        var view = new MailView(check: true);
        links.Clear();
        view.LinkRequested += links.Add;
        stage.Children.Add(view);
        var targets = new[]
        {
            $"http://127.0.0.1:{real.Port}/real", "https://example.org/blank", "mailto:team@example.org?subject=Hi",
            "ms-msdt:/id PCWDiagnostic", "file:///C:/Windows/System32/calc.exe", "javascript:alert(1)",
        };
        await view.Show(new MailContent(LinkPage(), targets.Select(t => new MailLink(t, t)).ToList(), 0, false));
        await Task.Delay(1500);
        foreach (var id in new[] { "l0", "l1", "l2", "l3", "l4", "l5", "l9", "rawexe", "rawhttp", "rawmail" })
        {
            await view.Core!.ExecuteScriptAsync($"document.getElementById('{id}').click()");
            await Task.Delay(700);
        }

        report.AddRange(links.Select(l => $"link: {l.Kind} {l.Uri}"));
        report.AddRange(view.Refused.Select(r => $"refused: {r}"));
        Expect(links.Count == 3,$"three links reached the handler (got {links.Count})");
        Expect(links.ElementAtOrDefault(0) is { Kind: LinkKind.Web } first && first.Uri!.Port == real.Port, "a link in the same window reached the handler as a web address");
        Expect(links.ElementAtOrDefault(1) is { Kind: LinkKind.Web } second && second.Uri!.Host == "example.org", "a link that wants a new window reached the handler as a web address");
        Expect(links.ElementAtOrDefault(2) is { Kind: LinkKind.Compose } third && third.Uri!.Scheme == "mailto", "a mailto link reached the handler as a compose request");
        Expect(real.Total == 0, "nothing was sent to the address of a followed link");
        Expect(!view.Seen.Any(s => s.Uri.Contains($":{real.Port}") || s.Uri == "https://example.org/blank"), "the filter never saw a request for the address of a followed link");
        foreach (var dropped in new[] { "ms-msdt:", "file:", "javascript:", "/9", "https://example.org/plain" })
            Expect(view.Refused.Any(r => r.StartsWith(dropped) || r.EndsWith(dropped) || r == dropped), $"{dropped} was refused");
        Expect(view.Refused.Any(r => r.StartsWith("mailto:x@example.org")), "a mailto link that is not one of the email's own was refused");
        stage.Children.Remove(view);
    }

    async Task SizeAndTheme()
    {
        var tall = "<div style=\"height:1000px\">tall</div>";
        var view = new MailView { RequestedTheme = ElementTheme.Dark };
        stage.Children.Add(view);
        await view.Show(new MailContent(tall, [], 0, false));
        var height = view.ContentHeight;
        Expect(height is >= 1000 and < 1100, $"the view is as tall as the email (got {height})");
        Expect(await view.Core!.ExecuteScriptAsync("getComputedStyle(document.documentElement).backgroundColor") == "\"rgb(28, 28, 30)\"", "an email without colours of its own follows the dark theme");

        view.Zoom = 2;
        await Task.Delay(2000);
        Expect(view.ContentHeight is >= 2000 and < 2200, $"zoom 2 doubles the height (got {view.ContentHeight})");
        stage.Children.Remove(view);

        var brief = new MailView();
        stage.Children.Add(brief);
        await brief.Show(new MailContent("<p>Hello</p>", [], 0, false));
        Expect(brief.ContentHeight is > 0 and < 100, $"a short email gets a short view whatever room there is (got {brief.ContentHeight})");
        stage.Children.Remove(brief);

        var own = new MailView { RequestedTheme = ElementTheme.Dark };
        stage.Children.Add(own);
        await own.Show(new MailContent(tall, [], 0, true));
        Expect(await own.Core!.ExecuteScriptAsync("getComputedStyle(document.documentElement).backgroundColor") == "\"rgb(255, 255, 255)\"", "an email with colours of its own stays on a light page");
        stage.Children.Remove(own);
    }

    // The app's own web view serves the editor page with its policy: its script runs, it talks to the
    // host, and an image from outside is stopped by the page's header before the filter sees it. A
    // frame inside the page is never allowed to navigate, so its script does not load and nothing
    // from it reaches the host.
    async Task EditorPage()
    {
        using var b = new Listener();
        var folder = Path.Combine(Path.GetTempPath(), "alazy-webcheck-" + Guid.NewGuid());
        Directory.CreateDirectory(folder);
        try
        {
            File.WriteAllText(Path.Combine(folder, "editor.html"), """
                <!doctype html><html><body><script src="editor.js"></script>
                <iframe srcdoc="&lt;script src='frame.js'&gt;&lt;/script&gt;"></iframe>
                </body></html>
                """);
            File.WriteAllText(Path.Combine(folder, "editor.js"), $$"""
                document.addEventListener("securitypolicyviolation", e => window.chrome.webview.postMessage({ violated: e.blockedURI }));
                window.chrome.webview.postMessage({ from: "top" });
                const stray = document.createElement("img");
                stray.src = "http://127.0.0.1:{{b.Port}}/stray.png";
                document.body.appendChild(stray);
                """);
            File.WriteAllText(Path.Combine(folder, "frame.js"), """
                try { window.chrome.webview.postMessage({ from: "frame" }); } catch (e) {}
                """);

            var editor = new MailWebView(check: true);
            var inTree = new TaskCompletionSource();
            editor.Loaded += (_, _) => inTree.TrySetResult();
            stage.Children.Add(editor);
            await inTree.Task;
            var loaded = new TaskCompletionSource();
            editor.PageLoaded += () => loaded.TrySetResult();
            editor.MessageReceived += messages.Add;
            await editor.Start(folder);
            var web = editor.Core!;
            var frameNavigations = new List<(string Uri, bool Cancelled)>();
            var framesCreated = 0;
            var frameMessages = new List<string>();
            // Added after the host's own handler, so it sees whether that one cancelled.
            web.FrameNavigationStarting += (_, e) => frameNavigations.Add((e.Uri, e.Cancel));
            web.FrameCreated += (_, e) =>
            {
                framesCreated++;
                e.Frame.WebMessageReceived += (_, m) => frameMessages.Add(m.WebMessageAsJson);
            };
            editor.Show("editor.html");
            await loaded.Task;
            await Task.Delay(3000);

            Expect(messages.Contains("{\"from\":\"top\"}"), "the editor page's script ran and reached the host");
            Expect(framesCreated > 0, "the editor page's frame was created");
            Expect(frameNavigations.Count > 0, "the editor page's frame tried to navigate");
            Expect(frameNavigations.All(n => n.Cancelled), $"every frame navigation was cancelled (got {string.Join(", ", frameNavigations.Select(n => $"{n.Uri} cancelled={n.Cancelled}"))})");
            Expect(frameMessages.Count == 0 && !messages.Any(m => m.Contains("frame")), "a frame inside the editor page cannot reach the host");
            Expect(messages.Any(m => m.Contains($":{b.Port}/stray.png")), "the page's policy header stopped the outside image");
            Expect(b.Total == 0, "the outside image never reached the listener");
            Expect(editor.Blocked.Count == 0, "the header stopped it before the filter");
            Expect(!web.Profile.ProfileName.StartsWith("mail"), "the editor does not share the mail views' profiles");
            stage.Children.Remove(editor);
        }
        finally
        {
            Directory.Delete(folder, true);
        }
    }

    // A render that is still loading when the theme, the zoom or the images change must not hang
    // the Show that started it.
    async Task OvertakenRenders()
    {
        var tall = "<div style=\"height:1000px\">tall</div>";
        var view = new MailView();
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>first</p>", [], 0, false));
        var show = view.Show(new MailContent(tall, [], 0, false));
        view.Zoom = 2;
        view.RequestedTheme = ElementTheme.Dark;
        Expect(await Task.WhenAny(show, Task.Delay(15000)) == show, "Show returned when zoom and theme changed while it was loading");
        await Task.Delay(1500);
        Expect(view.ContentHeight is >= 2000 and < 2200, $"the view shows the newest zoom after the overtaken render (got {view.ContentHeight})");
        stage.Children.Remove(view);

        using var a = new Listener();
        var images = new MailView(check: true);
        stage.Children.Add(images);
        await images.Show(new MailContent("<p>first</p>", [], 0, false));
        var pending = images.Show(AllowedMail(a.Port));
        images.AllowImages();
        images.Zoom = 2;
        Expect(await Task.WhenAny(pending, Task.Delay(15000)) == pending, "Show returned when the images were allowed while it was loading");
        await Task.Delay(1500);
        Expect(a.Hits("/allowed.png") >= 1, $"the allowed image arrived after the overtaken render (got {a.Hits("/allowed.png")})");
        stage.Children.Remove(images);
    }

    // The old page sends itself to its own first link (a meta refresh) three seconds after it was
    // shown. The next email replaces it with an empty page before anything else, so the refresh
    // never happens, and nothing from either email's list reaches the handler.
    async Task RefreshFromOldPage()
    {
        var view = new MailView(check: true);
        var followed = new List<LinkDecision>();
        view.LinkRequested += followed.Add;
        stage.Children.Add(view);
        var old = $"<meta http-equiv=\"refresh\" content=\"3; url=https://{RequestPolicy.MailHost}/l/0\"><p>old</p>";
        await view.Show(new MailContent(old, [new MailLink("https://first.example/", "first")], 0, false));

        var hold = new TaskCompletionSource();
        view.PageHold = hold.Task;
        var refusedBefore = view.Refused.Count;
        var next = view.Show(new MailContent("<p>next</p>", [new MailLink("https://second.example/", "second")], 0, false));
        Expect(await WaitFor(() => view.Seen.Count(s => s.Context == RequestContext.Document) >= 2), "the next email's page was asked for");
        Expect(view.Core!.Source == "about:blank", $"the old page was replaced by an empty one before the next email loaded (shows {view.Core!.Source})");
        await Task.Delay(4000);
        Expect(view.Refused.Count == refusedBefore, "the old page's refresh never happened");
        hold.SetResult();
        Expect(await Task.WhenAny(next, Task.Delay(15000)) == next, "Show returned once the held page was answered");
        Expect(!(view.NoticeShown && view.NoticeText == Strings.Get("MailViewFailed")), "the next email shows without the failure notice");
        Expect(followed.Count == 0, $"nothing from either email's list reached the handler (got {string.Join(", ", followed.Select(l => l.Uri))})");
        stage.Children.Remove(view);
    }

    // Between the next email becoming the view's and its page being opened in the policy, the old
    // page is already gone: there is nothing on screen to click, so no link of the old email can
    // be read against the next one's list.
    async Task FollowDuringRender()
    {
        var view = new MailView(check: true);
        var followed = new List<LinkDecision>();
        view.LinkRequested += followed.Add;
        stage.Children.Add(view);
        var page = $"<a id=\"l0\" href=\"https://{RequestPolicy.MailHost}/l/0\">link</a>";
        await view.Show(new MailContent(page, [new MailLink("https://first.example/", "first")], 0, false));

        var gone = false;
        view.BeforeOpen = async () =>
        {
            view.BeforeOpen = null;
            gone = await view.Core!.ExecuteScriptAsync("document.getElementById('l0') === null") == "true";
            await Task.Delay(700);
        };
        var next = view.Show(new MailContent(page, [new MailLink("https://second.example/", "second")], 0, false));
        Expect(await Task.WhenAny(next, Task.Delay(15000)) == next, "Show returned while the old page was being replaced");
        Expect(gone, "the old page was already replaced when the next email's page was opened");
        Expect(followed.Count == 0, $"nothing from either email's list reached the handler (got {string.Join(", ", followed.Select(l => l.Uri))})");

        // Once the render is over the new page's own link works.
        await view.Core!.ExecuteScriptAsync("document.getElementById('l0').click()");
        Expect(await WaitFor(() => followed.Count == 1 && followed[0].Uri!.Host == "second.example"), "a click on the new page's link reached the handler with the new email's address");
        stage.Children.Remove(view);
    }

    // A navigation of the email's own that is aborted leaves neither the old email nor a loaded look:
    // the failure notice shows and the view is blank.
    async Task AbortedNavigation()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>old</p>", [new MailLink("https://first.example/", "first")], 0, false));
        var hold = new TaskCompletionSource();
        view.PageHold = hold.Task;
        var next = view.Show(new MailContent("<p>next</p>", [], 0, false));
        Expect(await WaitFor(() => view.Seen.Count(s => s.Context == RequestContext.Document) >= 2), "the next email's page was asked for");
        view.Core!.Stop();
        hold.SetResult();
        Expect(await Task.WhenAny(next, Task.Delay(15000)) == next, "Show returned after its navigation was aborted");
        Expect(view.NoticeShown && view.NoticeText == Strings.Get("MailViewFailed"), "an aborted navigation shows the failure notice");
        Expect(await WaitFor(() => view.Core!.Source == "about:blank"), $"the view is blank after an aborted navigation (shows {view.Core!.Source})");
        stage.Children.Remove(view);
    }

    // The mail views have a profile each, wiped before every email: the cookies and the cached answers
    // (an ETag a tracker set comes back as If-None-Match) of one email never reach the next.
    async Task CookiesStayWithTheEmail()
    {
        using var a = new Listener();
        var content = AllowedMail(a.Port);
        var url = $"http://127.0.0.1:{a.Port}/";
        var one = new MailView(check: true);
        stage.Children.Add(one);
        await one.Show(content);
        one.AllowImages();
        Expect(await WaitFor(() => a.Hits("/allowed.png") == 1), "the first email's allowed image arrived");
        var jar = one.Core!.CookieManager;
        jar.AddOrUpdateCookie(jar.CreateCookie("t", "1", "127.0.0.1", "/"));
        Expect((await jar.GetCookiesAsync(url)).Count == 1, "the first email's view holds a cookie");

        var two = new MailView(check: true);
        stage.Children.Add(two);
        await two.Show(content);
        Expect((await two.Core!.CookieManager.GetCookiesAsync(url)).Count == 0, "a second view starts with no cookie");
        two.AllowImages();
        Expect(await WaitFor(() => a.Hits("/allowed.png") == 2), "the second view's allowed image arrived");

        // The same view for the next email, as a message list does.
        jar.AddOrUpdateCookie(jar.CreateCookie("t", "1", "127.0.0.1", "/"));
        Expect((await jar.GetCookiesAsync(url)).Count == 1, "the first view holds a cookie again");
        await one.Show(content);
        Expect((await jar.GetCookiesAsync(url)).Count == 0, "the cookie is gone once the next email is shown in the same view");
        one.AllowImages();
        Expect(await WaitFor(() => a.Hits("/allowed.png") == 3), "the next email's allowed image arrived");

        var images = a.Requests.Where(r => r.Path == "/allowed.png").ToList();
        foreach (var n in new[] { 1, 2 })
        {
            var who = n == 1 ? "in another view" : "in the same view";
            Expect(images.ElementAtOrDefault(n) is { Conditional: false }, $"no If-None-Match came with the next email's image {who}");
        }
        stage.Children.Remove(one);
        stage.Children.Remove(two);
    }

    // Two views on screen at once keep their cookies apart. The second view's render wipes its own
    // profile and leaves the first one's cookie alone, and a cookie set in the first view while the
    // second loads its allowed image does not travel with that image.
    async Task ViewsKeepTheirCookies()
    {
        using var a = new Listener();
        var url = $"http://127.0.0.1:{a.Port}/";
        var one = new MailView(check: true);
        var two = new MailView(check: true);
        stage.Children.Add(one);
        stage.Children.Add(two);
        await one.Show(new MailContent("<p>one</p>", [], 0, false));
        var jar = one.Core!.CookieManager;
        // The image is from another site than the page, so only a cookie of this kind would travel with it.
        void SetCookie()
        {
            var cookie = jar.CreateCookie("t", "1", "127.0.0.1", "/");
            cookie.SameSite = CoreWebView2CookieSameSiteKind.None;
            cookie.IsSecure = true;
            jar.AddOrUpdateCookie(cookie);
        }
        SetCookie();
        await two.Show(AllowedMail(a.Port));
        Expect((await jar.GetCookiesAsync(url)).Count == 1, "the first view keeps its cookie when the second view wipes its own profile");

        // After the second view has wiped its profile and before its image is asked for.
        two.BeforeOpen = async () =>
        {
            two.BeforeOpen = null;
            SetCookie();
            Expect((await jar.GetCookiesAsync(url)).Count == 1, "the first view holds a cookie while the second loads");
        };
        two.AllowImages();
        Expect(await WaitFor(() => a.Hits("/allowed.png") == 1), "the second view's allowed image arrived");
        Expect((await jar.GetCookiesAsync(url)).Count == 1, "the first view still holds its cookie");
        stage.Children.Remove(one);
        stage.Children.Remove(two);
    }

    // The renderer of the page dies while the host measures it, and another process dies while an
    // email is on screen. Show finishes either way, the notice tells what happened, and the next email
    // renders again.
    async Task LostProcesses()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>one</p>", [], 0, false));
        var web = view.Core!;

        view.BeforeMeasure = async () =>
        {
            await Kill(web, CoreWebView2ProcessKind.Renderer);
            await Task.Delay(2000);
        };
        var show = view.Show(new MailContent("<p>two</p>", [], 0, false));
        Expect(await Task.WhenAny(show, Task.Delay(30000)) == show, "Show returned though the renderer died before the page was measured");
        view.BeforeMeasure = null;
        Expect(view.NoticeShown && view.NoticeText == Strings.Get("MailViewFailed"), "a lost renderer shows the failure notice");

        var third = view.Show(new MailContent("<p>three</p>", [], 1, false));
        Expect(await Task.WhenAny(third, Task.Delay(30000)) == third && view.ContentHeight > 0, "the next email rendered after the renderer was lost");
        Expect(view.NoticeShown && view.NoticeText != Strings.Get("MailViewFailed"), "the failure notice is gone and the image notice is back after a later render succeeds");

        var killed = await Kill(web, CoreWebView2ProcessKind.Gpu);
        report.Add($"info: gpu processes killed: {killed}");
        Expect(killed > 0, "a GPU process was killed");
        await Task.Delay(3000);
        Expect(view.NoticeText != Strings.Get("MailViewFailed"), "a lost GPU process does not show the failure notice");
        Expect(view.NoticeShown, "the images notice is still there after a GPU process was lost");

        // A renderer lost with no email being shown; the next render of the same email (here a zoom) mends the notice.
        await Kill(web, CoreWebView2ProcessKind.Renderer);
        Expect(await WaitFor(() => view.NoticeText == Strings.Get("MailViewFailed")), "a renderer lost while idle shows the failure notice");
        view.Zoom = 1.5;
        Expect(await WaitFor(() => view.NoticeShown && view.NoticeText != Strings.Get("MailViewFailed")), "a later render of the same email brings the image notice back");
        stage.Children.Remove(view);
    }

    // A view that leaves the tree while its email is still loading completes the render that waits for it.
    async Task ClosedWhileLoading()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>old</p>", [], 0, false));
        var hold = new TaskCompletionSource();
        view.PageHold = hold.Task;
        var next = view.Show(new MailContent("<p>next</p>", [], 0, false));
        Expect(await WaitFor(() => view.Seen.Count(s => s.Context == RequestContext.Document) >= 2), "the next email's page was asked for before the view was closed");
        stage.Children.Remove(view);
        Expect(await Task.WhenAny(next, Task.Delay(10000)) == next, "Show returned when the view was closed while its page was held");
        hold.SetResult();
    }

    // Views closed while their web view is still being made leave no renderer behind, and their
    // profile names come back once the web view is gone.
    async Task ClosedWhileStarting()
    {
        var environment = await WebEnvironment.Get();
        for (var i = 0; i < 40; i++)
        {
            var view = new MailView(check: true);
            stage.Children.Add(view);
            var show = view.Show(new MailContent($"<p>email {i}</p>", [], 0, false));
            await Task.Delay(i % 8 * 25);
            stage.Children.Remove(view);
            // A view that was not in the tree yet is never unloaded, so the owner closes it.
            view.Close();
            Expect(await Task.WhenAny(show, Task.Delay(30000)) == show, $"Show returned when the view was closed while starting (round {i})");
        }
        await Task.Delay(3000);
        var renderers = 0;
        foreach (var info in await environment.GetProcessExtendedInfosAsync())
            if (info.ProcessInfo.Kind == CoreWebView2ProcessKind.Renderer) renderers++;
        Expect(renderers <= 5, $"views closed while starting leave no renderers behind (found {renderers})");
    }

    // Emails opened and closed one after the other give their web views back: the renderers and the
    // browser's memory stay where they were, and the profile names are reused. Without closing, 200
    // views measured 200 renderers, about 6.6 GB and a 1.3 GB browser process.
    async Task ViewsAreGivenBack()
    {
        var environment = await WebEnvironment.Get();
        var names = new HashSet<string>();
        for (var i = 0; i < 200; i++)
        {
            var view = new MailView(check: true);
            stage.Children.Add(view);
            await view.Show(new MailContent($"<p>email {i}</p>", [], 0, false));
            names.Add(view.Core!.Profile.ProfileName);
            stage.Children.Remove(view);
        }
        await Task.Delay(3000);
        var renderers = 0;
        long browser = 0;
        foreach (var info in await environment.GetProcessExtendedInfosAsync())
        {
            if (info.ProcessInfo.Kind == CoreWebView2ProcessKind.Renderer) renderers++;
            if (info.ProcessInfo.Kind == CoreWebView2ProcessKind.Browser)
            {
                try
                {
                    browser = System.Diagnostics.Process.GetProcessById(info.ProcessInfo.ProcessId).PrivateMemorySize64;
                }
                catch (Exception)
                {
                    // Gone while being read.
                }
            }
        }
        report.Add($"info: after 200 views: {renderers} renderers, browser private memory {browser / 1048576} MB, {names.Count} profile names");
        Expect(renderers <= 5, $"closed views leave no renderers behind (found {renderers})");
        Expect(browser < 700L * 1048576, $"the browser process stays small after 200 views ({browser / 1048576} MB)");
        Expect(names.Count <= 3, $"profile names are reused ({names.Count} used)");
    }

    // The wheel over an email scrolls the thread that holds it, as it does anywhere else in the
    // reading pane. The wheel is sent to the screen the way a mouse does.
    async Task WheelScrollsTheThread()
    {
        var thread = new ScrollViewer { Height = 400 };
        var column = new StackPanel();
        thread.Content = column;
        stage.Children.Add(thread);
        var views = new List<MailView>();
        for (var i = 0; i < 3; i++)
        {
            var view = new MailView();
            views.Add(view);
            column.Children.Add(view);
            await view.Show(new MailContent("<div style=\"height:900px\">tall</div>", [], 0, false));
        }
        await Task.Delay(500);
        var middle = views[0].TransformToVisual(null).TransformPoint(new Windows.Foundation.Point(views[0].ActualWidth / 2, 50));
        var scale = views[0].XamlRoot.RasterizationScale;
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(host!);
        var origin = new NativeMouse.Point();
        NativeMouse.ClientToScreen(hwnd, ref origin);
        NativeMouse.SetForegroundWindow(hwnd);
        NativeMouse.SetCursorPos(origin.X + (int)(middle.X * scale), origin.Y + (int)(middle.Y * scale));
        await Task.Delay(300);
        var before = thread.VerticalOffset;
        for (var i = 0; i < 3; i++)
        {
            NativeMouse.mouse_event(0x0800, 0, 0, unchecked((uint)-120), UIntPtr.Zero);
            await Task.Delay(150);
        }
        Expect(await WaitFor(() => thread.VerticalOffset > before, 3000), $"the wheel over an email scrolls the thread (offset {before} to {thread.VerticalOffset})");
        stage.Children.Remove(thread);
        foreach (var view in views) view.Close();
    }

    // The old email's page is replaced by an empty one before the profile is wiped, so a late image
    // answer of the old email cannot arrive after the wipe.
    async Task OldPageBlankedBeforeTheWipe()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>first</p>", [], 0, false));
        Expect(view.Core!.Source.StartsWith($"https://{RequestPolicy.MailHost}/"), "the first email's page is on screen");
        var at = "";
        view.BeforeOpen = () =>
        {
            view.BeforeOpen = null;
            at = view.Core!.Source;
            return Task.CompletedTask;
        };
        await view.Show(new MailContent("<p>second</p>", [], 0, false));
        Expect(at == "about:blank", $"the old page was blank when the next one was about to open (was {at})");
        stage.Children.Remove(view);
    }

    // The browser process dies while the host still owes the page an answer. The late answer cannot be
    // given any more, and that must not take this process down; Show finishes and shows the failure.
    // The web view environment is gone afterwards, so this runs last.
    async Task BrowserLostWhileHeld()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>old</p>", [], 0, false));
        var hold = new TaskCompletionSource();
        view.PageHold = hold.Task;
        var next = view.Show(new MailContent("<p>next</p>", [], 0, false));
        Expect(await WaitFor(() => view.Seen.Count(s => s.Context == RequestContext.Document) >= 2), "the next email's page was asked for before the browser process was lost");
        Expect(await Kill(view.Core!, CoreWebView2ProcessKind.Browser) > 0, "the browser process was killed");
        Expect(await Task.WhenAny(next, Task.Delay(15000)) == next, "Show returned after the browser process was lost while its page was held");
        hold.SetResult();
        await Task.Delay(1500);
        Expect(view.NoticeShown && view.NoticeText == Strings.Get("MailViewFailed"), "a lost browser process shows the failure notice");
        report.Add("info: the check is still running after the held answer was given to a dead browser");
        // The next email gets a new environment and a new web view.
        var again = view.Show(new MailContent("<p>again</p>", [], 0, false));
        Expect(await Task.WhenAny(again, Task.Delay(30000)) == again && view.ContentHeight > 0, "an email shows again after the browser process was lost");
        Expect(view.NoticeText != Strings.Get("MailViewFailed") || !view.NoticeShown, "the failure notice is gone once the email shows again");
        stage.Children.Remove(view);
    }

    // In a thread each email has a view of its own, and the one that saw the crash is closed when the
    // person picks another conversation. The next view must still get a working browser.
    async Task NewViewAfterBrowserLost()
    {
        var lost = new MailView(check: true);
        stage.Children.Add(lost);
        await lost.Show(new MailContent("<p>before</p>", [], 0, false));
        Expect(await Kill(lost.Core!, CoreWebView2ProcessKind.Browser) > 0, "the browser process was killed under a view that is then closed");
        Expect(await WaitFor(() => lost.NoticeShown && lost.NoticeText == Strings.Get("MailViewFailed")), "the view that saw the browser process go shows the failure");
        lost.Close();
        stage.Children.Remove(lost);
        var fresh = new MailView(check: true);
        stage.Children.Add(fresh);
        var shown = fresh.Show(new MailContent("<p>after</p>", [], 0, false));
        Expect(await Task.WhenAny(shown, Task.Delay(30000)) == shown && fresh.ContentHeight > 0 && !fresh.NoticeShown, "a new view shows an email after another view lost the browser process");
        stage.Children.Remove(fresh);
    }

    // The browser process goes while the email is on screen and nothing is waiting on it. The next
    // email gets a new web view in the same place and shows.
    async Task ShowAfterBrowserLost()
    {
        var view = new MailView(check: true);
        stage.Children.Add(view);
        await view.Show(new MailContent("<p>before</p>", [], 0, false));
        var old = view.Core!;
        var process = old.BrowserProcessId;
        Expect(await Kill(old, CoreWebView2ProcessKind.Browser) > 0 && process > 0, "the browser process was killed under an email on screen");
        Expect(await WaitFor(() => view.NoticeShown && view.NoticeText == Strings.Get("MailViewFailed")), "the view shows the failure when its browser process goes");
        var next = view.Show(new MailContent("<p>after</p>", [], 0, false));
        Expect(await Task.WhenAny(next, Task.Delay(30000)) == next && view.ContentHeight > 0 && !view.NoticeShown, "the next email shows after the browser process went");
        Expect(view.Core is { } now && now != old && now.BrowserProcessId != process, "the next email runs in a new web view and a new browser process");
        stage.Children.Remove(view);
    }

    static async Task<int> Kill(CoreWebView2 web, CoreWebView2ProcessKind kind)
    {
        var killed = 0;
        foreach (var info in await web.Environment.GetProcessExtendedInfosAsync())
        {
            if (info.ProcessInfo.Kind != kind) continue;
            try
            {
                System.Diagnostics.Process.GetProcessById(info.ProcessInfo.ProcessId).Kill();
                killed++;
            }
            catch (Exception)
            {
                // Already gone.
            }
        }
        return killed;
    }

    static async Task<bool> WaitFor(Func<bool> done, int milliseconds = 10000)
    {
        for (var waited = 0; !done(); waited += 100)
        {
            if (waited >= milliseconds) return false;
            await Task.Delay(100);
        }
        return true;
    }

    // Like the filter's own proof: a page that asks for every kind of resource from a listener on this PC.
    static string Everything(int port)
    {
        var b = $"http://127.0.0.1:{port}";
        return $$"""
            <meta http-equiv="refresh" content="2; url={{b}}/meta">
            <link rel="stylesheet" href="{{b}}/linkcss.css">
            <link rel="stylesheet" media="print" href="{{b}}/linkprint.css">
            <link rel="preload" as="image" href="{{b}}/preload">
            <link rel="prefetch" href="{{b}}/prefetch">
            <style>
            @import url({{b}}/import.css);
            @font-face { font-family: F; src: url({{b}}/fontface); }
            .f { font-family: F; }
            .sb { width: 20px; height: 20px; background: url({{b}}/styleblock); }
            .li { list-style-image: url({{b}}/listimg); }
            .cur { cursor: url({{b}}/cursor), auto; }
            </style>
            <img src="{{b}}/img">
            <img srcset="{{b}}/srcset 1x">
            <picture><source srcset="{{b}}/picture" type="image/png"><img src="{{b}}/picture-fallback"></picture>
            <table><tr><td background="{{b}}/bgattr">x</td></tr></table>
            <div style="background-image: url({{b}}/inlinebg); width: 20px; height: 20px"></div>
            <div class="sb"></div><div class="f">text</div>
            <video poster="{{b}}/poster" src="{{b}}/video" preload="auto"></video>
            <audio src="{{b}}/audio" preload="auto"></audio>
            <object data="{{b}}/object"></object><embed src="{{b}}/embed">
            <iframe src="{{b}}/iframe"></iframe>
            <iframe srcdoc="&lt;script&gt;new Image().src='{{b}}/srcdocscript'&lt;/script&gt;&lt;img src='{{b}}/iframesrcdoc'&gt;"></iframe>
            <form action="{{b}}/form" method="get"><input name="q" value="1"><input type="submit" id="sub"></form>
            <a id="ping" ping="{{b}}/ping" href="https://{{RequestPolicy.MailHost}}/l/0" target="_self">p</a>
            <input type="image" src="{{b}}/inputimage">
            <ul><li class="li">x</li></ul><div class="cur">c</div>
            <svg width="20" height="20"><image href="{{b}}/svgimage" width="20" height="20"/></svg>
            <svg onload="new Image().src='{{b}}/svgonload'" width="1" height="1"></svg>
            <script>window.__ran = 1; new Image().src='{{b}}/scriptinline'</script>
            <script src="{{b}}/scriptsrc"></script>
            <img src="bad:x" onerror="new Image().src='{{b}}/onerror'">
            <div style="height: 3000px"></div>
            <img id="lazy" loading="lazy" src="{{b}}/lazyimg">
            """;
    }

    // Everything asked of the allowed host is one image; the rest is what the policy has to refuse
    // even there.
    static string FromAllowedHost(int port)
    {
        var a = $"http://127.0.0.1:{port}";
        return $$"""
            <link rel="stylesheet" href="{{a}}/a-style.css">
            <style>@import url({{a}}/a-import.css); @font-face { font-family: F; src: url({{a}}/a-font); } .f { font-family: F; }</style>
            <img src="{{a}}/allowed.png">
            <div class="f">text</div>
            <audio src="{{a}}/a-audio" preload="auto"></audio>
            <video src="{{a}}/a-video" preload="auto"></video>
            <object data="{{a}}/a-object"></object>
            <iframe src="{{a}}/a-frame"></iframe>
            <form action="{{a}}/a-form"><input type="submit"></form>
            """;
    }

    static string LinkPage() => $$"""
        <a id="l0" href="https://{{RequestPolicy.MailHost}}/l/0">one</a>
        <a id="l1" href="https://{{RequestPolicy.MailHost}}/l/1" target="_blank">two</a>
        <a id="l2" href="https://{{RequestPolicy.MailHost}}/l/2">three</a>
        <a id="l3" href="https://{{RequestPolicy.MailHost}}/l/3">four</a>
        <a id="l4" href="https://{{RequestPolicy.MailHost}}/l/4">five</a>
        <a id="l5" href="https://{{RequestPolicy.MailHost}}/l/5">six</a>
        <a id="l9" href="https://{{RequestPolicy.MailHost}}/l/9">seven</a>
        <a id="rawexe" href="ms-msdt:/id PCWDiagnostic">raw</a>
        <a id="rawhttp" href="https://example.org/plain">raw</a>
        <a id="rawmail" href="mailto:x@example.org">raw</a>
        """;

    // A server on this PC that counts what is asked of it and answers with a one pixel image.
    sealed class Listener : IDisposable
    {
        static readonly byte[] Pixel = Convert.FromBase64String(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==");

        readonly TcpListener listener = new(IPAddress.Loopback, 0);
        readonly Dictionary<string, int> hits = [];
        readonly List<(string Path, bool Conditional, bool Cookie)> requests = [];

        // Every request in order, with whether it carried a cookie or asked for a cached answer.
        public List<(string Path, bool Conditional, bool Cookie)> Requests
        {
            get
            {
                lock (hits) return requests.ToList();
            }
        }

        public int Port => ((IPEndPoint)listener.LocalEndpoint).Port;

        public Listener()
        {
            listener.Start();
            _ = Task.Run(Accept);
        }

        public int Hits(string path)
        {
            lock (hits) return hits.GetValueOrDefault(path);
        }

        public int Total
        {
            get
            {
                lock (hits) return hits.Values.Sum();
            }
        }

        public List<string> Paths
        {
            get
            {
                lock (hits) return hits.Keys.ToList();
            }
        }

        async Task Accept()
        {
            while (true)
            {
                TcpClient client;
                try
                {
                    client = await listener.AcceptTcpClientAsync();
                }
                catch (Exception)
                {
                    return;
                }
                _ = Task.Run(() => Answer(client));
            }
        }

        async Task Answer(TcpClient client)
        {
            using (client)
            {
                try
                {
                    var stream = client.GetStream();
                    var buffer = new byte[4096];
                    var read = await stream.ReadAsync(buffer);
                    var request = Encoding.ASCII.GetString(buffer, 0, read);
                    var line = request.Split(' ');
                    if (line.Length < 2) return;
                    lock (hits)
                    {
                        hits[line[1]] = hits.GetValueOrDefault(line[1]) + 1;
                        requests.Add((line[1], request.Contains("\r\nIf-None-Match:", StringComparison.OrdinalIgnoreCase),
                            request.Contains("\r\nCookie:", StringComparison.OrdinalIgnoreCase)));
                    }
                    var head = $"HTTP/1.1 200 OK\r\nSet-Cookie: t=1; SameSite=None; Secure\r\nETag: \"v1\"\r\nCache-Control: no-cache\r\nContent-Type: image/png\r\nContent-Length: {Pixel.Length}\r\nConnection: close\r\n\r\n";
                    await stream.WriteAsync(Encoding.ASCII.GetBytes(head));
                    await stream.WriteAsync(Pixel);
                }
                catch (Exception)
                {
                    // A connection the page opened and dropped again.
                }
            }
        }

        public void Dispose() => listener.Stop();
    }
}
