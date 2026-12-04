using System.Collections.Concurrent;
using System.Runtime.InteropServices;

namespace LazyMail;

// The icon in the notification area. A hidden window owns it and receives its clicks; it is not
// message-only because those never get the TaskbarCreated broadcast.
// The first menu entry is also what a click on the icon runs.
sealed class TrayIcon : IDisposable
{
    public const string WindowClass = "AlazyTray";

    const uint CallbackMessage = 0x8001;
    const uint WmCommand = 0x0111;
    const uint WmNull = 0x0000;
    const uint WmContextMenu = 0x007B;
    const uint NinSelect = 0x0400;
    const uint NinKeySelect = 0x0401;
    const uint NimAdd = 0, NimDelete = 2, NimSetVersion = 4;
    const uint NifMessage = 1, NifIcon = 2, NifTip = 4;
    const uint MfString = 0, TpmReturnCmd = 0x100, TpmRightButton = 2;
    static readonly ConcurrentDictionary<IntPtr, TrayIcon> Live = new();
    static readonly WindowProc StaticProc = Dispatch;
    static readonly object ClassLock = new();
    static bool classRegistered;

    delegate IntPtr WindowProc(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct NotifyIconData
    {
        public uint Size;
        public IntPtr Window;
        public uint Id;
        public uint Flags;
        public uint CallbackMessage;
        public IntPtr Icon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Tip;
        public uint State;
        public uint StateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Info;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string InfoTitle;
        public uint InfoFlags;
        public Guid Item;
        public IntPtr BalloonIcon;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct WindowClassData
    {
        public uint Size;
        public uint Style;
        public WindowProc Proc;
        public int ClassExtra;
        public int WindowExtra;
        public IntPtr Instance;
        public IntPtr Icon;
        public IntPtr Cursor;
        public IntPtr Background;
        public string? MenuName;
        public string ClassName;
        public IntPtr SmallIcon;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct IconInfo
    {
        public bool Icon;
        public uint HotspotX;
        public uint HotspotY;
        public IntPtr Mask;
        public IntPtr Color;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern bool Shell_NotifyIconW(uint message, ref NotifyIconData data);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern ushort RegisterClassExW(ref WindowClassData data);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr CreateWindowExW(uint exStyle, string className, string? name, uint style, int x, int y, int width, int height,
        IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr DefWindowProcW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    static extern bool DestroyWindow(IntPtr window);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern uint RegisterWindowMessageW(string name);

    [DllImport("user32.dll")]
    static extern IntPtr CreatePopupMenu();

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern bool AppendMenuW(IntPtr menu, uint flags, UIntPtr id, string text);

    [DllImport("user32.dll")]
    static extern int TrackPopupMenu(IntPtr menu, uint flags, int x, int y, int reserved, IntPtr window, IntPtr rect);

    [DllImport("user32.dll")]
    static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    static extern bool DestroyMenu(IntPtr menu);

    [DllImport("user32.dll")]
    static extern bool SetForegroundWindow(IntPtr window);

    [DllImport("user32.dll")]
    static extern bool DestroyIcon(IntPtr icon);

    [DllImport("user32.dll")]
    static extern IntPtr CreateIconIndirect(ref IconInfo info);

    [DllImport("gdi32.dll")]
    static extern IntPtr CreateBitmap(int width, int height, uint planes, uint bits, byte[]? pixels);

    [DllImport("gdi32.dll")]
    static extern bool DeleteObject(IntPtr handle);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr GetModuleHandleW(string? name);

    readonly IReadOnlyList<(int Id, string Text)> menu;
    readonly Action<int> run;
    readonly string tip;
    readonly IntPtr window;
    readonly IntPtr icon;
    readonly uint taskbarCreated;

    public TrayIcon(string tip, Rgb tile, IReadOnlyList<(int Id, string Text)> menu, Action<int> run)
    {
        this.tip = tip;
        this.menu = menu;
        this.run = run;
        taskbarCreated = RegisterWindowMessageW("TaskbarCreated");
        var instance = GetModuleHandleW(null);
        // One class and one procedure for the whole run, so a later icon never inherits an earlier one's callback.
        lock (ClassLock)
        {
            if (!classRegistered)
            {
                var data = new WindowClassData
                {
                    Size = (uint)Marshal.SizeOf<WindowClassData>(),
                    Proc = StaticProc,
                    Instance = instance,
                    ClassName = WindowClass,
                };
                RegisterClassExW(ref data);
                classRegistered = true;
            }
        }
        window = CreateWindowExW(0, WindowClass, WindowClass, 0, 0, 0, 0, 0, IntPtr.Zero, IntPtr.Zero, instance, IntPtr.Zero);
        Live[window] = this;
        icon = MakeIcon(tile);
        Add();
    }

    NotifyIconData Data() => new()
    {
        Size = (uint)Marshal.SizeOf<NotifyIconData>(),
        Window = window,
        Id = 1,
        Flags = NifMessage | NifIcon | NifTip,
        CallbackMessage = CallbackMessage,
        Icon = icon,
        Tip = tip,
        Info = "",
        InfoTitle = "",
    };

    void Add()
    {
        var data = Data();
        Shell_NotifyIconW(NimAdd, ref data);
        data.Version = 4;
        Shell_NotifyIconW(NimSetVersion, ref data);
    }

    static IntPtr Dispatch(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam) =>
        Live.TryGetValue(hwnd, out var tray) ? tray.Handle(hwnd, message, wParam, lParam) : DefWindowProcW(hwnd, message, wParam, lParam);

    IntPtr Handle(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam)
    {
        if (message == CallbackMessage)
        {
            switch ((uint)(lParam.ToInt64() & 0xFFFF))
            {
                case NinSelect or NinKeySelect:
                    run(menu[0].Id);
                    break;
                case WmContextMenu:
                    // Version 4 packs the position of the click in wParam.
                    ShowMenu((short)(wParam.ToInt64() & 0xFFFF), (short)((wParam.ToInt64() >> 16) & 0xFFFF));
                    break;
            }
            return IntPtr.Zero;
        }
        if (message == WmCommand)
        {
            run((int)(wParam.ToInt64() & 0xFFFF));
            return IntPtr.Zero;
        }
        if (message == taskbarCreated)
        {
            Add();
            return IntPtr.Zero;
        }
        return DefWindowProcW(hwnd, message, wParam, lParam);
    }

    void ShowMenu(int x, int y)
    {
        var popup = CreatePopupMenu();
        foreach (var (id, text) in menu) AppendMenuW(popup, MfString, (UIntPtr)id, text);
        // Without this the menu stays open when the person clicks elsewhere.
        SetForegroundWindow(window);
        var chosen = TrackPopupMenu(popup, TpmReturnCmd | TpmRightButton, x, y, 0, window, IntPtr.Zero);
        DestroyMenu(popup);
        PostMessageW(window, WmNull, IntPtr.Zero, IntPtr.Zero);
        if (chosen != 0) run(chosen);
    }

    public void Dispose()
    {
        var data = Data();
        Shell_NotifyIconW(NimDelete, ref data);
        Live.TryRemove(window, out _);
        DestroyWindow(window);
        DestroyIcon(icon);
    }

    // A placeholder until the icon files are drawn: a rounded tile in `tile` with a white envelope.
    static IntPtr MakeIcon(Rgb tile)
    {
        const int size = 32;
        var pixels = new byte[size * size * 4];
        for (var y = 0; y < size; y++)
        {
            for (var x = 0; x < size; x++)
            {
                var (px, py) = (x + 0.5, y + 0.5);
                var alpha = Math.Clamp(Coverage(px, py, size, 7), 0, 1);
                var (r, g, b) = (tile.R, tile.G, tile.B);
                var inEnvelope = px is >= 7 and <= 25 && py is >= 10 and <= 23;
                var onFlap = inEnvelope && FlapDistance(px, py) < 1.1;
                if (inEnvelope && !onFlap) (r, g, b) = (255, 255, 255);
                var at = (y * size + x) * 4;
                pixels[at] = b;
                pixels[at + 1] = g;
                pixels[at + 2] = r;
                pixels[at + 3] = (byte)Math.Round(alpha * 255);
            }
        }
        var info = new IconInfo
        {
            Icon = true,
            Color = CreateBitmap(size, size, 1, 32, pixels),
            Mask = CreateBitmap(size, size, 1, 1, new byte[size * size / 8]),
        };
        var handle = CreateIconIndirect(ref info);
        DeleteObject(info.Color);
        DeleteObject(info.Mask);
        return handle;
    }

    // How much of the pixel at (x, y) lies inside a square of `size` with corners rounded by `radius`.
    static double Coverage(double x, double y, double size, double radius)
    {
        var dx = Math.Max(Math.Abs(x - size / 2) - (size / 2 - radius), 0);
        var dy = Math.Max(Math.Abs(y - size / 2) - (size / 2 - radius), 0);
        return radius + 0.5 - Math.Sqrt(dx * dx + dy * dy);
    }

    // The distance to the two strokes of the envelope's flap.
    static double FlapDistance(double x, double y)
    {
        static double ToSegment(double x, double y, double ax, double ay, double bx, double by)
        {
            var (vx, vy) = (bx - ax, by - ay);
            var t = Math.Clamp(((x - ax) * vx + (y - ay) * vy) / (vx * vx + vy * vy), 0, 1);
            return Math.Sqrt(Math.Pow(x - (ax + t * vx), 2) + Math.Pow(y - (ay + t * vy), 2));
        }
        return Math.Min(ToSegment(x, y, 8, 11, 16, 17.5), ToSegment(x, y, 16, 17.5, 24, 11));
    }
}
