param(
    [int]$ProcessId,
    [ValidateSet('state','observe','click','controls','cancel-dialog','external-target','focus-other','screenshot')]
    [string]$Action = 'state',
    [string]$Name,
    [string]$OutputPath,
    [int]$DurationMs = 2000,
    [long]$OtherHandle
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PluginFocusProbe {
    public delegate bool Callback(IntPtr window, IntPtr data);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr window, StringBuilder text, int count);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr window, StringBuilder text, int count);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr window, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr window, uint command);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr first, IntPtr second);
    public class WindowInfo { public long Handle, Owner; public string Title, Class; public bool Visible; }
    public static WindowInfo[] Windows(uint process) {
        var windows = new List<WindowInfo>();
        EnumWindows((window, data) => {
            uint owner; GetWindowThreadProcessId(window, out owner);
            uint ownerProcess; GetWindowThreadProcessId(GetWindow(window,4), out ownerProcess);
            // Native plugin helpers can create dialogs owned by the host HWND.
            if (owner != process && ownerProcess != process) return true;
            var title = new StringBuilder(512); GetWindowText(window, title, title.Capacity);
            var cls = new StringBuilder(128); GetClassName(window, cls, cls.Capacity);
            windows.Add(new WindowInfo {Handle=window.ToInt64(), Owner=GetWindow(window,4).ToInt64(), Title=title.ToString(), Class=cls.ToString(), Visible=IsWindowVisible(window)});
            return true;
        }, IntPtr.Zero);
        return windows.ToArray();
    }
    public class Sample { public long Ms, ForegroundHandle, ForegroundRoot; public bool Visible, Foreground; }
    public static Sample State(IntPtr main, long ms) {
        var foreground = GetForegroundWindow();
        var root = GetAncestor(foreground, 2);
        return new Sample {Ms=ms, Visible=IsWindowVisible(main), Foreground=root==main, ForegroundHandle=foreground.ToInt64(), ForegroundRoot=root.ToInt64()};
    }
}
'@
[void][PluginFocusProbe]::SetProcessDPIAware()
if ($Action -eq 'external-target') {
    $target = [PluginFocusProbe]::GetAncestor([PluginFocusProbe]::GetForegroundWindow(),2)
    $title = [Text.StringBuilder]::new(128)
    [void][PluginFocusProbe]::GetWindowText($target,$title,$title.Capacity)
    if ($title.ToString() -eq 'bBar' -or -not [PluginFocusProbe]::IsWindowVisible($target)) {
        throw 'Run the regression from a visible external window, such as a terminal'
    }
    $target.ToInt64()
    exit
}
if ($Action -eq 'focus-other') {
    if (-not [PluginFocusProbe]::IsWindowVisible([IntPtr]$OtherHandle)) { throw 'External window is no longer visible' }
    $rect = [PluginFocusProbe+Rect]::new()
    [void][PluginFocusProbe]::GetWindowRect([IntPtr]$OtherHandle,[ref]$rect)
    # Click its caption rather than changing any application content.
    [void][PluginFocusProbe]::SetCursorPos($rect.Left+70,$rect.Top+15)
    [PluginFocusProbe]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [PluginFocusProbe]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
    exit
}
$windows = [PluginFocusProbe]::Windows([uint32]$ProcessId)
$main = @($windows | Where-Object { $_.Title -eq 'bBar' })
if ($main.Count -ne 1) { throw "Expected one main window for process $ProcessId" }
$handle = [IntPtr]$main[0].Handle
if ($Action -eq 'state') {
    @{ State=[PluginFocusProbe]::State($handle,0); Windows=$windows } | ConvertTo-Json -Depth 4 -Compress
    exit
}
if ($Action -eq 'cancel-dialog') {
    $dialogs = @($windows | Where-Object { $_.Class -eq '#32770' -and $_.Visible -and $_.Owner -eq $handle.ToInt64() })
    if ($dialogs.Count -ne 1) { throw 'Expected one owned native dialog' }
    [void][PluginFocusProbe]::PostMessage([IntPtr]$dialogs[0].Handle, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    $dialogs[0] | ConvertTo-Json -Compress
    exit
}
if ($Action -eq 'screenshot') {
    [void][PluginFocusProbe]::SetThreadDpiAwarenessContext([IntPtr](-4))
    if (-not [PluginFocusProbe]::IsWindowVisible($handle)) { throw 'Cannot capture hidden main window' }
    Add-Type -AssemblyName System.Drawing
    $rect = [PluginFocusProbe+Rect]::new()
    [void][PluginFocusProbe]::GetWindowRect($handle,[ref]$rect)
    $bitmap = [Drawing.Bitmap]::new($rect.Right-$rect.Left,$rect.Bottom-$rect.Top)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try { $graphics.CopyFromScreen($rect.Left,$rect.Top,0,0,$bitmap.Size); $bitmap.Save($OutputPath,[Drawing.Imaging.ImageFormat]::Png) }
    finally { $graphics.Dispose(); $bitmap.Dispose() }
    exit
}
if ($Action -eq 'click' -or $Action -eq 'controls') {
    $root = [Windows.Automation.AutomationElement]::FromHandle($handle)
    function Read-Controls {
        $elements = $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
        for ($i = 0; $i -lt $elements.Count; $i++) {
            $element = $elements.Item($i)
            if ($element.Current.Name) { $element }
        }
    }
    $controls = @(Read-Controls)
    if ($Action -eq 'controls') {
        @($controls | ForEach-Object { @{Name=$_.Current.Name;Type=$_.Current.ControlType.ProgrammaticName;Enabled=$_.Current.IsEnabled} }) | ConvertTo-Json -Compress
        exit
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $controls = @(Read-Controls)
        $button = @($controls | Where-Object { $_.Current.Name -eq $Name -and $_.Current.ControlType.ProgrammaticName -eq 'ControlType.Button' })
        if ($button.Count -eq 1 -and $button[0].Current.IsEnabled) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($button.Count -ne 1 -or -not $button[0].Current.IsEnabled) {
        $names = @($controls | ForEach-Object { $_.Current.Name }) -join ', '
        throw "Expected one enabled button: $Name; found $($button.Count); controls: $names"
    }
    $rect = $button[0].Current.BoundingRectangle
    if ($rect.IsEmpty) { throw 'Button has no visible bounds' }
    if (-not ([PluginFocusProbe]::State($handle,0)).Foreground) { throw 'Host must be foreground before clicking' }
}
$samples = [Collections.Generic.List[object]]::new()
$timer = [Diagnostics.Stopwatch]::StartNew()
$samples.Add([PluginFocusProbe]::State($handle,0))
if ($Action -eq 'click') {
    [void][PluginFocusProbe]::SetCursorPos([int]($rect.Left+$rect.Width/2),[int]($rect.Top+$rect.Height/2))
    [PluginFocusProbe]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [PluginFocusProbe]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
}
while ($timer.ElapsedMilliseconds -lt $DurationMs) {
    $samples.Add([PluginFocusProbe]::State($handle,$timer.ElapsedMilliseconds))
    Start-Sleep -Milliseconds 10
}
$result = @{Action=$Action;Name=$Name;DurationMs=$timer.ElapsedMilliseconds;Samples=$samples.ToArray()}
$result | ConvertTo-Json -Depth 4 | Set-Content -Encoding UTF8 -LiteralPath $OutputPath
@{Count=$samples.Count;FirstHidden=($samples | Where-Object { -not $_.Visible } | Select-Object -First 1);Last=$samples[$samples.Count-1]} | ConvertTo-Json -Compress
