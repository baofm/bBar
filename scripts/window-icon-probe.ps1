param([Parameter(Mandatory=$true)][int]$ProcessId,[Parameter(Mandatory=$true)][string]$OutputDirectory)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Drawing,UIAutomationClient,UIAutomationTypes
Add-Type -ReferencedAssemblies System.Drawing @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
public static class WindowIconProbe {
 public delegate bool Callback(IntPtr hwnd,IntPtr state);
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback,IntPtr state);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint id);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
 [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr hwnd,uint message,IntPtr wParam,IntPtr lParam,uint flags,uint timeout,out IntPtr result);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string className,string title);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd,out Rect rect);
 [DllImport("shell32.dll",PreserveSig=false)] private static extern void SHGetPropertyStoreForWindow(IntPtr hwnd,ref Guid iid,[MarshalAs(UnmanagedType.Interface)] out IPropertyStore store);
 [DllImport("ole32.dll")] private static extern int PropVariantClear(ref Variant value);
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
 [StructLayout(LayoutKind.Sequential)] private struct Key { public Guid format; public uint id; }
 [StructLayout(LayoutKind.Explicit,Size=24)] private struct Variant { [FieldOffset(0)] public ushort type; [FieldOffset(8)] public IntPtr value; }
 [ComImport,Guid("886d8eeb-8cf2-4446-8d02-cdba1dbdcf99"),InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
 private interface IPropertyStore {
  void GetCount(out uint count); void GetAt(uint index,out Key key); void GetValue(ref Key key,out Variant value);
  void SetValue(ref Key key,ref Variant value); void Commit();
 }
 public static string AppId(IntPtr hwnd) {
  var iid=typeof(IPropertyStore).GUID; IPropertyStore store; SHGetPropertyStoreForWindow(hwnd,ref iid,out store);
  var key=new Key{format=new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"),id=5}; Variant value;
  try { store.GetValue(ref key,out value); try {return value.type==31||value.type==8?Marshal.PtrToStringUni(value.value):null;} finally {PropVariantClear(ref value);} }
  finally {Marshal.ReleaseComObject(store);}
 }
 public static Dictionary<long,string> List(uint process) {
  var result=new Dictionary<long,string>();
  EnumWindows((hwnd,state)=>{uint id;GetWindowThreadProcessId(hwnd,out id);if(id==process){var text=new StringBuilder(512);GetWindowText(hwnd,text,512);if(text.Length>0)result[hwnd.ToInt64()]=text.ToString();}return true;},IntPtr.Zero);
  return result;
 }
 public static bool SaveIcon(IntPtr hwnd,int kind,string path) {
  IntPtr icon; if(SendMessageTimeout(hwnd,0x007f,new IntPtr(kind),IntPtr.Zero,2,1000,out icon)==IntPtr.Zero||icon==IntPtr.Zero)return false;
  using(var bitmap=Icon.FromHandle(icon).ToBitmap())bitmap.Save(path,ImageFormat.Png);return true;
 }
 public static void Capture(IntPtr hwnd,string path) {
  Rect r;GetWindowRect(hwnd,out r);using(var bitmap=new Bitmap(r.right-r.left,r.bottom-r.top)){using(var g=Graphics.FromImage(bitmap))g.CopyFromScreen(r.left,r.top,0,0,bitmap.Size);bitmap.Save(path,ImageFormat.Png);}
 }
}
'@
[WindowIconProbe]::SetProcessDPIAware() | Out-Null
$directory=[IO.Path]::GetFullPath($OutputDirectory)
[IO.Directory]::CreateDirectory($directory) | Out-Null
$windows=@([WindowIconProbe]::List([uint32]$ProcessId).GetEnumerator() | ForEach-Object {
  $handle=[IntPtr]$_.Key
  $small=Join-Path $directory ($_.Key.ToString()+'-small.png')
  $big=Join-Path $directory ($_.Key.ToString()+'-big.png')
  [pscustomobject]@{handle=$_.Key;title=$_.Value;visible=[WindowIconProbe]::IsWindowVisible($handle);appId=[WindowIconProbe]::AppId($handle);small=if([WindowIconProbe]::SaveIcon($handle,0,$small)){$small}else{$null};big=if([WindowIconProbe]::SaveIcon($handle,1,$big)){$big}else{$null}}
})
$taskbar=[WindowIconProbe]::FindWindow('Shell_TrayWnd',$null)
[WindowIconProbe]::Capture($taskbar,(Join-Path $directory 'taskbar.png'))
$elements=[System.Windows.Automation.AutomationElement]::FromHandle($taskbar).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
$buttons=@($elements | Where-Object {$_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and -not $_.Current.IsOffscreen} | ForEach-Object {[pscustomobject]@{name=$_.Current.Name;rect=$_.Current.BoundingRectangle.ToString()}})
$record=[pscustomobject]@{processId=$ProcessId;windows=$windows;taskbar=$buttons}
$json=$record | ConvertTo-Json -Depth 5
[IO.File]::WriteAllText((Join-Path $directory 'windows.json'),$json,[Text.UTF8Encoding]::new($false))
$json
