param([Parameter(Mandatory=$true)][int]$ProcessId)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class BBarPerformanceShortcut {
  public delegate bool Callback(IntPtr window,IntPtr state);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback,IntPtr state);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr window,StringBuilder text,int size);
  [DllImport("user32.dll")] public static extern uint SendInput(uint count,Input[] inputs,int size);
  [StructLayout(LayoutKind.Sequential)] public struct Keyboard { public ushort key,scan;public uint flags,time;public UIntPtr extra; }
  [StructLayout(LayoutKind.Explicit,Size=32)] public struct Union { [FieldOffset(0)] public Keyboard keyboard; }
  [StructLayout(LayoutKind.Sequential)] public struct Input { public uint type;public Union data; }
  public static long Show(uint target) {
    bool found=false,visible=false;
    EnumWindows((window,state)=>{uint process;GetWindowThreadProcessId(window,out process);if(process==target){var title=new StringBuilder(256);GetWindowText(window,title,256);if(title.ToString()=="bBar"){found=true;visible|=IsWindowVisible(window);}}return true;},IntPtr.Zero);
    if(!found||visible)throw new InvalidOperationException("Isolated performance host must be hidden before shortcut measurement");
    ushort[] keys={0x11,0x12,0x10,0x7A,0x7A,0x10,0x12,0x11};
    var inputs=new Input[keys.Length];
    for(int i=0;i<keys.Length;i++){inputs[i].type=1;inputs[i].data.keyboard.key=keys[i];inputs[i].data.keyboard.flags=i>=4?2u:0u;}
    long started=DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
    if(SendInput((uint)inputs.Length,inputs,Marshal.SizeOf(typeof(Input)))!=inputs.Length)throw new InvalidOperationException("Shortcut SendInput failed");
    return started;
  }
}
'@
[BBarPerformanceShortcut]::Show([uint32]$ProcessId)
