param([Parameter(Mandatory=$true)][int]$ProcessId,[double]$X=-1,[double]$Y=-1)
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TrayMenuInput {
 public delegate bool Callback(IntPtr h,IntPtr p);
 [StructLayout(LayoutKind.Sequential)] public struct Rect {public int left,top,right,bottom;}
 [StructLayout(LayoutKind.Sequential)] public struct IconId {public uint size;public IntPtr window;public uint id;public Guid guid;}
 [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback,IntPtr data);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint message,IntPtr w,IntPtr l);
 [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref IconId icon,out Rect rect);
 public static IntPtr Find(uint pid) {
  IntPtr result=IntPtr.Zero;
  EnumWindows((h,p)=>{uint owner;GetWindowThreadProcessId(h,out owner);if(owner!=pid)return true;var name=new StringBuilder(256);GetClassName(h,name,256);if(name.ToString()!="tray_icon_app")return true;result=h;return false;},IntPtr.Zero);
  if(result==IntPtr.Zero)throw new InvalidOperationException("Target process has no tray icon");
  return result;
 }
 public static Rect IconRect(IntPtr window) {
  // tray-icon 0.25 consumes id 1 for its builder and id 2 for the native icon.
  var icon=new IconId {size=(uint)Marshal.SizeOf(typeof(IconId)),window=window,id=2};
  Rect rect;Marshal.ThrowExceptionForHR(Shell_NotifyIconGetRect(ref icon,out rect));return rect;
 }
}
'@
[TrayMenuInput]::SetProcessDPIAware() | Out-Null
$handle=[TrayMenuInput]::Find($ProcessId)
if($X -lt 0 -or $Y -lt 0){$rect=[TrayMenuInput]::IconRect($handle);$X=($rect.left+$rect.right)/2;$Y=($rect.top+$rect.bottom)/2}
[TrayMenuInput]::SetCursorPos([int]$X,[int]$Y) | Out-Null
if(-not [TrayMenuInput]::PostMessage($handle,6002,[IntPtr]2,[IntPtr]0x0205)){throw 'Tray right-click notification failed'}
