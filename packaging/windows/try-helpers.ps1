# What try.ps1 and try-dictation.ps1 have in common. They set $Out, the folder for pictures.
$script:failed = @()

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Native {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr a, string b);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr a, System.Text.StringBuilder b);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr a, IntPtr b);
    public static void SetText(IntPtr control, string text) { SendMessage(control, 0x000C, IntPtr.Zero, text); }
    public static string Text(IntPtr control) {
        var text = new System.Text.StringBuilder(256);
        SendMessage(control, 0x000D, (IntPtr)text.Capacity, text);
        return text.ToString();
    }
    public static void Press(IntPtr button) { PostMessage(button, 0x00F5, IntPtr.Zero, IntPtr.Zero); }
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, System.Text.StringBuilder text, int size);
    [StructLayout(LayoutKind.Sequential)] public struct Area { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Area area);
    public static string Title() {
        var text = new System.Text.StringBuilder(4096);
        GetWindowText(GetForegroundWindow(), text, text.Capacity);
        return text.ToString();
    }
    public static void Click(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(2, 0, 0, 0, UIntPtr.Zero);
        mouse_event(4, 0, 0, 0, UIntPtr.Zero);
    }
    public static void Down(byte key, bool extended) { keybd_event(key, 0, extended ? 1u : 0u, UIntPtr.Zero); }
    public static void Up(byte key, bool extended) { keybd_event(key, 0, extended ? 3u : 2u, UIntPtr.Zero); }
}
'@
[Native]::SetProcessDPIAware() | Out-Null

function Check([string]$what, [bool]$ok) {
    Write-Host ("{0}  {1}" -f $(if ($ok) { 'ok    ' } else { 'FAILED' }), $what)
    if (-not $ok) { $script:failed += $what }
}
function Picture([string]$name) {
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $picture.Save("$Out\$name.png")
    $graphics.Dispose(); $picture.Dispose()
}
function WaitFor([scriptblock]$condition, [int]$seconds = 20) {
    $until = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $until) { if (& $condition) { return $true }; Start-Sleep -Milliseconds 200 }
    return $false
}
function Running { @(Get-Process word-flow -ErrorAction SilentlyContinue) }
function Tap([byte[]]$keys) {
    foreach ($key in $keys) { [Native]::Down($key, $false) }
    [array]::Reverse($keys)
    foreach ($key in $keys) { [Native]::Up($key, $false) }
}
function Finish {
    if ($script:failed) { Write-Host "`nFailed:"; $script:failed | ForEach-Object { Write-Host "  $_" }; exit 1 }
    exit 0
}
