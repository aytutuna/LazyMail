# Reads the DPI awareness of another process's window. The reading process makes itself per-monitor
# aware first, otherwise Windows would answer for it with virtualized values.
Add-Type -Namespace Alazy -Name Dpi -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
[DllImport("user32.dll")] public static extern IntPtr GetWindowDpiAwarenessContext(IntPtr hwnd);
[DllImport("user32.dll")] public static extern int GetAwarenessFromDpiAwarenessContext(IntPtr value);
[DllImport("user32.dll")] public static extern bool AreDpiAwarenessContextsEqual(IntPtr a, IntPtr b);
[DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
'@
[void][Alazy.Dpi]::SetProcessDpiAwarenessContext([IntPtr](-4))

function Get-WindowDpi([IntPtr] $Hwnd) {
    $context = [Alazy.Dpi]::GetWindowDpiAwarenessContext($Hwnd)
    $names = @('unaware', 'system', 'per-monitor')
    $awareness = $names[[Alazy.Dpi]::GetAwarenessFromDpiAwarenessContext($context)]
    if ([Alazy.Dpi]::AreDpiAwarenessContextsEqual($context, [IntPtr](-4))) { $awareness = 'per-monitor-v2' }
    [pscustomobject]@{ Awareness = $awareness; Dpi = [Alazy.Dpi]::GetDpiForWindow($Hwnd) }
}
