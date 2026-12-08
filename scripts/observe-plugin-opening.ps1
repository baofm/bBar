param([int]$ProcessId,[string]$ReadyPath,[string]$StopPath,[string]$OutputPath)
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class OpeningWindows {
 public delegate bool Callback(IntPtr h,IntPtr p);
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
 [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback,IntPtr data);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,StringBuilder text,int count);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
 public class Item { public long Handle; public string Title; public bool Visible; public double Width,Height; }
 public static Item[] Read(uint pid) {
  var items=new List<Item>();
  EnumWindows((h,p)=>{uint owner;GetWindowThreadProcessId(h,out owner);if(owner!=pid)return true;
    var title=new StringBuilder(256);GetWindowText(h,title,256);var name=title.ToString();
    if(name!="bBar"&&!name.Contains("\u00b7"))return true;
    Rect r;GetClientRect(h,out r);double scale=GetDpiForWindow(h)/96.0;
    items.Add(new Item {Handle=h.ToInt64(),Title=name,Visible=IsWindowVisible(h),Width=(r.right-r.left)/scale,Height=(r.bottom-r.top)/scale});return true;
  },IntPtr.Zero);return items.ToArray();
 }
}
'@
$samples=[Collections.Generic.List[object]]::new()
[OpeningWindows]::SetThreadDpiAwarenessContext([IntPtr](-4)) | Out-Null
$previous=''
$deadline=[DateTime]::UtcNow.AddSeconds(15)
Set-Content -LiteralPath $ReadyPath -Value 'ready'
while([DateTime]::UtcNow -lt $deadline -and -not(Test-Path -LiteralPath $StopPath)) {
 $windows=[OpeningWindows]::Read([uint32]$ProcessId)
 $state=ConvertTo-Json -InputObject @($windows) -Compress
 if($state -ne $previous) {$samples.Add([pscustomobject]@{At=[DateTimeOffset]::Now.ToUnixTimeMilliseconds();Windows=@($windows)});$previous=$state}
 Start-Sleep -Milliseconds 10
}
ConvertTo-Json -InputObject @($samples.ToArray()) -Depth 5 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
