using System.Net;
using System.Net.Sockets;
using System.Text;
using Microsoft.UI.Xaml;

namespace LazyMail.WebCheck;

// Usage: LazyMail.WebCheck.exe <result file>. Writes what it found and exits 0 only if every check held.
public partial class App : Application
{
    const string Bare = """
        <!doctype html><html><body>
        <iframe sandbox="" srcdoc="&lt;img src='http://127.0.0.1:{P}/frame-img.png'&gt;"></iframe>
        <img src="http://127.0.0.1:{P}/top-img.png">
        <iframe srcdoc="&lt;script&gt;window.chrome.webview.postMessage({ from: 'frame' });&lt;/script&gt;"></iframe>
        <script>window.chrome.webview.postMessage({ from: "top" });</script>
        </body></html>
        """;

    const string Viewer = """<!doctype html><html><body><script src="viewer.js"></script></body></html>""";

    // Like the real viewer: a sandboxed frame with the email's own policy, and a stray image on the
    // page itself that the page's policy must stop before the host sees it.
    const string ViewerScript = """
        const q = new URLSearchParams(location.search);
        const ok = "http://127.0.0.1:" + q.get("ok");
        const other = "http://127.0.0.1:" + q.get("other");
        document.addEventListener("securitypolicyviolation", e =>
            window.chrome.webview.postMessage({ violated: e.blockedURI }));
        const frame = document.createElement("iframe");
        frame.setAttribute("sandbox", "");
        frame.srcdoc = '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src ' + ok + ' ' + other + '">'
            + '<img src="' + ok + '/ok.png"><img src="' + other + '/other.png">';
        document.body.appendChild(frame);
        const stray = document.createElement("img");
        stray.src = other + "/stray.png";
        document.body.appendChild(stray);
        """;

    readonly List<string> failures = [];
    readonly List<string> report = [];
    readonly List<string> messages = [];
    string resultFile = "";

    public App()
    {
        InitializeComponent();
    }

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        resultFile = Environment.GetCommandLineArgs()[1];
        var exit = 1;
        try
        {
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
        using var first = new Listener();
        using var second = new Listener();
        var folder = Path.Combine(Path.GetTempPath(), "alazy-webcheck-" + Guid.NewGuid());
        Directory.CreateDirectory(folder);
        File.WriteAllText(Path.Combine(folder, "bare.html"), Bare.Replace("{P}", first.Port.ToString()));
        File.WriteAllText(Path.Combine(folder, RequestPolicy.ViewerPage), Viewer);
        File.WriteAllText(Path.Combine(folder, "viewer.js"), ViewerScript);

        var view = new MailWebView();
        var shown = new TaskCompletionSource();
        view.Loaded += (_, _) => shown.TrySetResult();
        Window window = new() { Content = view };
        window.Activate();
        await shown.Task;
        await view.Start(folder);
        view.MessageReceived += messages.Add;

        // No policy on the page and nothing allowed: the page, its sandboxed frame and the
        // frame inside it all ask for an image on this PC, and the filter has to stop every one.
        await Load(view, "bare.html", []);
        Expect(first.Hits("/frame-img.png") == 0, "the image of the sandboxed frame never reached the listener");
        Expect(first.Hits("/top-img.png") == 0, "the image of the page never reached the listener");
        Expect(view.Blocked.Any(b => b.EndsWith($":{first.Port}/frame-img.png")), "the filter saw and refused the sandboxed frame's request");
        Expect(view.Blocked.Any(b => b.EndsWith($":{first.Port}/top-img.png")), "the filter saw and refused the page's request");
        Expect(messages.SequenceEqual(["{\"from\":\"top\"}"]), $"only the top page may talk to the host (got {string.Join(",", messages)})");

        // The viewer page, served with the policy header: one source allowed for the email, its
        // frame's own policy allows two, and a stray image on the page is outside the header.
        messages.Clear();
        await Load(view, $"viewer.html?ok={first.Port}&other={second.Port}", [$"http://127.0.0.1:{first.Port}/x.png"]);
        Expect(first.Hits("/ok.png") == 1, "the allowed image arrived once through both policies");
        Expect(second.Hits("/other.png") == 0, "an image the person did not allow stayed away");
        Expect(second.Hits("/stray.png") == 0, "the stray image stayed away");
        Expect(messages.Any(m => m.Contains($":{second.Port}/stray.png")), "the page's policy header stopped the stray image");
        Expect(!view.Blocked.Any(b => b.EndsWith("/stray.png")), "the header stopped it before the filter");

        window.Close();
    }

    static async Task Load(MailWebView view, string page, string[] allowed)
    {
        var loaded = new TaskCompletionSource();
        void Done() => loaded.TrySetResult();
        view.PageLoaded += Done;
        view.Show(page, allowed);
        await loaded.Task;
        view.PageLoaded -= Done;
        // Images and frames load after the page; give them time to come or to be refused.
        await Task.Delay(3000);
    }

    // A server on this PC that counts what is asked of it and answers with a one pixel image.
    sealed class Listener : IDisposable
    {
        static readonly byte[] Pixel = Convert.FromBase64String(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==");

        readonly TcpListener listener = new(IPAddress.Loopback, 0);
        readonly Dictionary<string, int> hits = [];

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
                var stream = client.GetStream();
                var buffer = new byte[4096];
                var read = await stream.ReadAsync(buffer);
                var line = Encoding.ASCII.GetString(buffer, 0, read).Split(' ');
                if (line.Length < 2) return;
                lock (hits) hits[line[1]] = hits.GetValueOrDefault(line[1]) + 1;
                var head = $"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {Pixel.Length}\r\nConnection: close\r\n\r\n";
                await stream.WriteAsync(Encoding.ASCII.GetBytes(head));
                await stream.WriteAsync(Pixel);
            }
        }

        public void Dispose() => listener.Stop();
    }
}
