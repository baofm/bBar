param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][long]$WindowHandle,
  [ValidateSet('status','ime-mode','keys','click','right-click','move','glide','drag','geometry','screenshot','focus')][string]$Action='status',
  [string]$Keys,
  [double]$X,
  [double]$Y,
  [int]$DeltaX,
  [int]$DeltaY,
  [ValidateRange(1,30)][int]$MoveInterval=10,
  [ValidateRange(0,1000)][int]$PressDuration=0,
  [int]$OpenStatus=1,
  [int]$Conversion=1,
  [string]$OutputPath
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class BBarDesktopInput {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int x,y; }
    [StructLayout(LayoutKind.Sequential)] public struct GuiInfo { public uint size,flags; public IntPtr active,focus,capture,menu,move,caret; public Rect caretRect; }
    [StructLayout(LayoutKind.Sequential)] public struct Keyboard { public ushort key,scan; public uint flags,time; public UIntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] public struct Mouse { public int x,y; public uint data,flags,time; public UIntPtr extra; }
    [StructLayout(LayoutKind.Explicit,Size=32)] public struct InputUnion { [FieldOffset(0)] public Keyboard keyboard; [FieldOffset(0)] public Mouse mouse; }
    [StructLayout(LayoutKind.Sequential)] public struct Input { public uint type; public InputUnion data; }
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint thread,ref GuiInfo info);
    [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint thread);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window,out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window,out Rect rect);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window,ref Point point);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtr(IntPtr window,int index);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window,uint attribute,out Rect rect,uint size);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern uint SendInput(uint count,Input[] input,int size);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code,uint map);
    [DllImport("imm32.dll")] public static extern IntPtr ImmGetContext(IntPtr window);
    [DllImport("imm32.dll")] public static extern bool ImmGetOpenStatus(IntPtr context);
    [DllImport("imm32.dll")] public static extern bool ImmSetOpenStatus(IntPtr context,bool open);
    [DllImport("imm32.dll")] public static extern bool ImmReleaseContext(IntPtr window,IntPtr context);
    [DllImport("imm32.dll")] public static extern IntPtr ImmGetDefaultIMEWnd(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr window,uint message,IntPtr parameter,IntPtr value);
    public static GuiInfo Focus(IntPtr window,uint process) {
        uint actual; var thread=GetWindowThreadProcessId(window,out actual);
        if(actual!=process) throw new InvalidOperationException("Window is not owned by the isolated test host");
        var info=new GuiInfo();info.size=(uint)Marshal.SizeOf(typeof(GuiInfo));
        if(!GetGUIThreadInfo(thread,ref info)) throw new InvalidOperationException("Cannot inspect foreground controls");
        return info;
    }
    public static void Press(ushort key) {
        var input=new Input[2];input[0].type=1;input[0].data.keyboard.key=key;input[0].data.keyboard.scan=(ushort)MapVirtualKey(key,0);input[1]=input[0];input[1].data.keyboard.flags=2;
        if(SendInput(2,input,Marshal.SizeOf(typeof(Input)))!=2) throw new InvalidOperationException("Keyboard SendInput failed");
    }
    public static void Chord(ushort[] keys) {
        var input=new Input[keys.Length*2];
        for(var i=0;i<keys.Length;i++) {
            input[i].type=1;input[i].data.keyboard.key=keys[i];input[i].data.keyboard.scan=(ushort)MapVirtualKey(keys[i],0);
            input[keys.Length+i].type=1;input[keys.Length+i].data.keyboard.key=keys[keys.Length-i-1];input[keys.Length+i].data.keyboard.scan=(ushort)MapVirtualKey(keys[keys.Length-i-1],0);input[keys.Length+i].data.keyboard.flags=2;
        }
        if(SendInput((uint)input.Length,input,Marshal.SizeOf(typeof(Input)))!=input.Length) throw new InvalidOperationException("Keyboard chord SendInput failed");
    }
    public static void Click(int x,int y,int duration) {
        SetCursorPos(x,y);Thread.Sleep(50);
        var input=new Input[2];input[0].data.mouse.flags=2;input[1].data.mouse.flags=4;
        if(duration==0) {
            if(SendInput(2,input,Marshal.SizeOf(typeof(Input)))!=2) throw new InvalidOperationException("Mouse SendInput failed");
            return;
        }
        if(SendInput(1,new[]{input[0]},Marshal.SizeOf(typeof(Input)))!=1) throw new InvalidOperationException("Mouse down failed");
        try { if(duration>0) Thread.Sleep(duration); }
        finally { if(SendInput(1,new[]{input[1]},Marshal.SizeOf(typeof(Input)))!=1) throw new InvalidOperationException("Mouse up failed"); }
    }
    public static void RightClick(int x,int y) {
        SetCursorPos(x,y);Thread.Sleep(50);
        var input=new Input[2];input[0].data.mouse.flags=8;input[1].data.mouse.flags=16;
        if(SendInput(2,input,Marshal.SizeOf(typeof(Input)))!=2) throw new InvalidOperationException("Right mouse SendInput failed");
    }
    public static void Drag(int x,int y,int dx,int dy) {
        SetCursorPos(x,y);Thread.Sleep(50);
        var input=new Input[1];input[0].data.mouse.flags=2;
        if(SendInput(1,input,Marshal.SizeOf(typeof(Input)))!=1) throw new InvalidOperationException("Mouse down failed");
        try {
            Thread.Sleep(180);
            for(var i=1;i<=10;i++){SetCursorPos(x+dx*i/10,y+dy*i/10);Thread.Sleep(20);}
        } finally {input[0].data.mouse.flags=4;SendInput(1,input,Marshal.SizeOf(typeof(Input)));}
    }
    public static void Glide(int x,int y,int dx,int dy,int interval) {
        for(var i=0;i<=120;i++){SetCursorPos(x+dx*i/120,y+dy*i/120);Thread.Sleep(interval);}
    }
}
'@
[BBarDesktopInput]::SetProcessDPIAware() | Out-Null
[BBarDesktopInput]::SetThreadDpiAwarenessContext([IntPtr](-4)) | Out-Null
$handle=[IntPtr]$WindowHandle
$focus=[BBarDesktopInput]::Focus($handle,[uint32]$ProcessId)
[uint32]$actualProcess=0
$thread=[BBarDesktopInput]::GetWindowThreadProcessId($handle,[ref]$actualProcess)
if ($Action -eq 'geometry') {
  $outer=New-Object BBarDesktopInput+Rect
  $client=New-Object BBarDesktopInput+Rect
  $origin=New-Object BBarDesktopInput+Point
  $caption=New-Object BBarDesktopInput+Rect
  [BBarDesktopInput]::GetWindowRect($handle,[ref]$outer) | Out-Null
  [BBarDesktopInput]::GetClientRect($handle,[ref]$client) | Out-Null
  [BBarDesktopInput]::ClientToScreen($handle,[ref]$origin) | Out-Null
  [Runtime.InteropServices.Marshal]::ThrowExceptionForHR([BBarDesktopInput]::DwmGetWindowAttribute($handle,5,[ref]$caption,16))
  [pscustomobject]@{x=$outer.left;y=$outer.top;width=$outer.right-$outer.left;height=$outer.bottom-$outer.top;clientWidth=$client.right;clientHeight=$client.bottom;topInset=$origin.y-$outer.top;leftInset=$origin.x-$outer.left;rightInset=$outer.right-$origin.x-$client.right;bottomInset=$outer.bottom-$origin.y-$client.bottom;scale=[BBarDesktopInput]::GetDpiForWindow($handle)/96.0;maximized=[BBarDesktopInput]::IsZoomed($handle);minimized=[BBarDesktopInput]::IsIconic($handle);nativeCaption=([BBarDesktopInput]::GetWindowLongPtr($handle,-16).ToInt64() -band 0x00C00000) -ne 0;nativeSystemMenu=([BBarDesktopInput]::GetWindowLongPtr($handle,-16).ToInt64() -band 0x00080000) -ne 0;captionButtonsWidth=$caption.right-$caption.left} | ConvertTo-Json -Compress
  exit
}
if ($Action -eq 'screenshot') {
  Add-Type -AssemblyName System.Drawing
  $rect=New-Object BBarDesktopInput+Rect
  [BBarDesktopInput]::GetWindowRect($handle,[ref]$rect) | Out-Null
  $bitmap=New-Object System.Drawing.Bitmap(($rect.right-$rect.left),($rect.bottom-$rect.top))
  $graphics=[System.Drawing.Graphics]::FromImage($bitmap)
  try { $graphics.CopyFromScreen($rect.left,$rect.top,0,0,$bitmap.Size);$bitmap.Save($OutputPath,[System.Drawing.Imaging.ImageFormat]::Png) }
  finally { $graphics.Dispose();$bitmap.Dispose() }
  exit
}
if ($Action -eq 'focus') {
  [BBarDesktopInput]::SetForegroundWindow($handle) | Out-Null
  Start-Sleep -Milliseconds 100
  if ([BBarDesktopInput]::GetForegroundWindow() -ne $handle) { throw 'Cannot focus isolated target window' }
  exit
}
if ($Action -ne 'status' -and [BBarDesktopInput]::GetForegroundWindow() -ne $handle) { throw 'Isolated target window must have foreground focus' }
if ($Action -eq 'keys') {
  $named=@{SPACE=0x20;ESC=0x1B;ENTER=0x0D;TAB=0x09;SHIFT=0x10;CTRL=0x11;ALT=0x12;BACKSPACE=0x08;UP=0x26;DOWN=0x28;LEFT=0x25;RIGHT=0x27;IME_ON=0x16;IME_OFF=0x1A}
  foreach ($key in $Keys.Split(',')) {
    $codes=@(foreach($part in $key.Split('+')) {
      if ($named.ContainsKey($part)) { $named[$part] }
      elseif ($part -match '^F([1-9]|1[0-2])$') { 0x6F + [int]$Matches[1] }
      elseif ($part -match '^[A-Z0-9]$') { [int][char]$part }
      else { throw "Unsupported test key: $part" }
    })
    [BBarDesktopInput]::Chord([uint16[]]$codes)
    Start-Sleep -Milliseconds 90
  }
  exit
}
if ($Action -in @('click','right-click','move','glide','drag')) {
  $point=New-Object BBarDesktopInput+Point
  $scale=[BBarDesktopInput]::GetDpiForWindow($handle)/96.0
  $point.x=[int]($X*$scale);$point.y=[int]($Y*$scale)
  [BBarDesktopInput]::ClientToScreen($handle,[ref]$point) | Out-Null
  if ($Action -eq 'drag') { [BBarDesktopInput]::Drag($point.x,$point.y,$DeltaX,$DeltaY) }
  elseif ($Action -eq 'glide') { [BBarDesktopInput]::Glide($point.x,$point.y,$DeltaX,$DeltaY,$MoveInterval) }
  elseif ($Action -eq 'move') { [BBarDesktopInput]::SetCursorPos($point.x,$point.y) | Out-Null }
  elseif ($Action -eq 'right-click') { [BBarDesktopInput]::RightClick($point.x,$point.y) }
  else { [BBarDesktopInput]::Click($point.x,$point.y,$PressDuration) }
  exit
}
$context=[BBarDesktopInput]::ImmGetContext($focus.focus)
$imeWindow=[BBarDesktopInput]::ImmGetDefaultIMEWnd($focus.focus)
[uint32]$focusProcess=0
$focusThread=[BBarDesktopInput]::GetWindowThreadProcessId($focus.focus,[ref]$focusProcess)
try {
  if ($Action -eq 'ime-mode') {
    [BBarDesktopInput]::SendMessage($imeWindow,0x283,[IntPtr]6,[IntPtr]$OpenStatus) | Out-Null
    [BBarDesktopInput]::SendMessage($imeWindow,0x283,[IntPtr]2,[IntPtr]$Conversion) | Out-Null
  }
  [pscustomobject]@{thread=$thread;foreground=[BBarDesktopInput]::GetForegroundWindow().ToInt64().ToString();focus=$focus.focus.ToInt64().ToString();focusProcess=$focusProcess;focusThread=$focusThread;layout=[BBarDesktopInput]::GetKeyboardLayout($focusThread).ToInt64().ToString('X');imeOpen=[BBarDesktopInput]::SendMessage($imeWindow,0x283,[IntPtr]5,[IntPtr]0).ToInt64();conversion=[BBarDesktopInput]::SendMessage($imeWindow,0x283,[IntPtr]1,[IntPtr]0).ToInt64();imeWindow=$imeWindow.ToInt64().ToString();context=$context.ToInt64().ToString()} | ConvertTo-Json -Compress
} finally { [BBarDesktopInput]::ImmReleaseContext($focus.focus,$context) | Out-Null }
