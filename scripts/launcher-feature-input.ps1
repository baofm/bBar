param([Parameter(Mandatory=$true)][int]$ProcessId,[ValidateSet('double-ctrl','double-right-ctrl','ctrl-chord-tap','command-key','clipboard','ball-click','ball-double-click','ball-right-click','ball-drag','ball-hold')][string]$Action,[string]$Text,[long]$WindowHandle,[int]$PressMilliseconds=80,[int]$ClickIntervalMilliseconds=100)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
if ([IO.Path]::GetFileName((Get-Process -Id $ProcessId).Path) -ne 'bbar-test.exe') { throw 'Only an isolated test host is allowed' }
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class LauncherFeatureInput {
  [StructLayout(LayoutKind.Sequential)] public struct Keyboard { public ushort key,scan; public uint flags,time; public UIntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct Mouse { public int x,y; public uint data,flags,time; public UIntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
  [StructLayout(LayoutKind.Explicit,Size=32)] public struct Union { [FieldOffset(0)] public Keyboard keyboard; [FieldOffset(0)] public Mouse mouse; }
  [StructLayout(LayoutKind.Sequential)] public struct Input { public uint type; public Union data; }
  [DllImport("user32.dll")] static extern uint SendInput(uint count,Input[] input,int size);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window,out Rect rect);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
  [DllImport("user32.dll")] static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
  public static void DoubleCtrl(bool right) {
    System.Windows.Forms.Application.DoEvents();
    Thread.Sleep(200);
    for(int stage=0;stage<4;stage++) {
      Console.WriteLine("stage="+stage+" foreground="+GetForegroundWindow()+" modifiers="+(GetAsyncKeyState(0x10)<0)+","+(GetAsyncKeyState(0x12)<0)+","+(GetAsyncKeyState(0x5B)<0)+","+(GetAsyncKeyState(0x5C)<0));
      keybd_event(right ? (byte)0xA3 : (byte)0xA2,0x1D,(stage%2==0 ? 0u : 2u)|(right ? 1u : 0u),UIntPtr.Zero);
      System.Windows.Forms.Application.DoEvents();
      Thread.Sleep(stage==1 ? 110 : 40);
    }
  }
  public static void CtrlChordTap() {
    Chord(new ushort[]{0x11,0x43});Thread.Sleep(110);
    keybd_event(0xA2,0x1D,0,UIntPtr.Zero);Thread.Sleep(40);
    keybd_event(0xA2,0x1D,2,UIntPtr.Zero);
  }
  public static void Chord(ushort[] keys) {
    var input=new Input[keys.Length*2];
    for(int i=0;i<keys.Length;i++){
      input[i].type=1;input[i].data.keyboard.key=keys[i];
      input[keys.Length+i].type=1;input[keys.Length+i].data.keyboard.key=keys[keys.Length-i-1];input[keys.Length+i].data.keyboard.flags=2;
    }
    if(SendInput((uint)input.Length,input,Marshal.SizeOf(typeof(Input)))!=input.Length)throw new Exception("SendInput failed");
  }
  public static void Ball(IntPtr window,uint process,string action,int pressMilliseconds,int clickIntervalMilliseconds) {
    System.Windows.Forms.Application.DoEvents();
    uint actual; GetWindowThreadProcessId(window,out actual);
    if(actual!=process)throw new Exception("Mouse target must belong to isolated test host");
    SetThreadDpiAwarenessContext(new IntPtr(-4)); Rect bounds; GetWindowRect(window,out bounds);
    int x=(bounds.left+bounds.right)/2,y=(bounds.top+bounds.bottom)/2;
    SetCursorPos(x,y);Thread.Sleep(100);
    bool right=action=="ball-right-click";
    int clicks=action=="ball-double-click" ? 2 : 1;
    for(int click=0;click<clicks;click++) {
      if(click>0)Thread.Sleep(clickIntervalMilliseconds);
      mouse_event(right ? 8u : 2u,0,0,0,UIntPtr.Zero);
      try {
        Thread.Sleep(action=="ball-hold" ? 750 : pressMilliseconds);
        if(action=="ball-drag")for(int step=1;step<=10;step++){SetCursorPos(x-10*step,y-5*step);Thread.Sleep(30);}
      } finally {mouse_event(right ? 16u : 4u,0,0,0,UIntPtr.Zero);}
    }
  }
}
'@
switch ($Action) {
  'double-ctrl' {
    [LauncherFeatureInput]::DoubleCtrl($false)
  }
  'double-right-ctrl' { [LauncherFeatureInput]::DoubleCtrl($true) }
  'ctrl-chord-tap' { [LauncherFeatureInput]::CtrlChordTap() }
  'command-key' { [LauncherFeatureInput]::Chord([uint16[]]@(0x11,0x12,0x10,0x78)) }
  'clipboard' { Set-Clipboard -Value $Text }
  default { [LauncherFeatureInput]::Ball([IntPtr]$WindowHandle,[uint32]$ProcessId,$Action,$PressMilliseconds,$ClickIntervalMilliseconds) }
}
