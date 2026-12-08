param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][ValidateSet('devtools','close-devtools','cancel-file','select-folder')][string]$Action,
  [string]$SessionToken,
  [string]$DialogTitle,
  [string]$FolderPath
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class BBarTemplateDesktop {
  public delegate bool Callback(IntPtr hwnd,IntPtr state);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback,IntPtr state);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint id);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd,StringBuilder text,int size);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd,int id);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint message,IntPtr first,IntPtr second);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll",SetLastError=true)] public static extern uint SendInput(uint count,Input[] inputs,int size);
  [StructLayout(LayoutKind.Sequential)] public struct Keyboard { public ushort key,scan;public uint flags,time;public UIntPtr extra; }
  [StructLayout(LayoutKind.Explicit,Size=32)] public struct InputUnion { [FieldOffset(0)] public Keyboard keyboard; }
  [StructLayout(LayoutKind.Sequential)] public struct Input { public uint type;public InputUnion data; }
  static void Key(ushort code,bool up,bool unicode=false) {
    var input=new Input();input.type=1;input.data.keyboard.key=unicode?(ushort)0:code;input.data.keyboard.scan=unicode?code:(ushort)0;input.data.keyboard.flags=(up?2u:0u)|(unicode?4u:0u);
    if(SendInput(1,new[]{input},Marshal.SizeOf(typeof(Input)))!=1)throw new InvalidOperationException("SendInput failed");
  }
  public static void NavigateFolder(IntPtr hwnd,string path) {
    SetForegroundWindow(hwnd);if(GetForegroundWindow()!=hwnd)throw new InvalidOperationException("Test folder dialog is not foreground");
    Key(0x11,false);Key(0x4C,false);Key(0x4C,true);Key(0x11,true);System.Threading.Thread.Sleep(100);
    foreach(char ch in path){Key(ch,false,true);Key(ch,true,true);}
    Key(0x0D,false);Key(0x0D,true);System.Threading.Thread.Sleep(400);
  }
  public static Dictionary<long,string> Windows(uint[] pids) {
    var result=new Dictionary<long,string>();var allowed=new HashSet<uint>(pids);
    EnumWindows((hwnd,state)=>{uint pid;GetWindowThreadProcessId(hwnd,out pid);if(allowed.Contains(pid)&&IsWindowVisible(hwnd)){var title=new StringBuilder(2048);GetWindowText(hwnd,title,title.Capacity);result.Add(hwnd.ToInt64(),title.ToString());}return true;},IntPtr.Zero);
    return result;
  }
}
'@
$processes=@(Get-CimInstance Win32_Process)
$allowed=[System.Collections.Generic.HashSet[uint32]]::new()
[void]$allowed.Add([uint32]$ProcessId)
do {
  $added=$false
  foreach($item in $processes) {
    if($allowed.Contains([uint32]$item.ParentProcessId) -and $allowed.Add([uint32]$item.ProcessId)) { $added=$true }
  }
} while($added)
$windows=[BBarTemplateDesktop]::Windows([uint32[]]@($allowed))
if($Action -eq 'select-folder') {
  $matching=@($windows.GetEnumerator()|Where-Object { $_.Value -eq $DialogTitle })
  if($matching.Count -eq 0){exit 2}
  if($matching.Count -ne 1){throw 'Expected one test folder dialog'}
  [BBarTemplateDesktop]::NavigateFolder([IntPtr]$matching[0].Key,$FolderPath)
  $button=[BBarTemplateDesktop]::GetDlgItem([IntPtr]$matching[0].Key,1)
  if($button -eq [IntPtr]::Zero){throw 'Test folder dialog has no submit button'}
  [void][BBarTemplateDesktop]::PostMessage($button,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero)
  exit
}
if($Action -eq 'cancel-file') {
  $matching=@($windows.GetEnumerator()|Where-Object { $_.Value -eq $DialogTitle })
  if($matching.Count -eq 0){exit 2}
  if($matching.Count -ne 1){throw 'Expected one test file dialog'}
  $button=[BBarTemplateDesktop]::GetDlgItem([IntPtr]$matching[0].Key,2)
  if($button -eq [IntPtr]::Zero){throw 'Test file dialog has no Cancel button'}
  [void][BBarTemplateDesktop]::PostMessage($button,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero)
  exit
}
if(-not $SessionToken.StartsWith('plugin-')){throw 'A test session token is required'}
$suffix=$SessionToken.Substring(7)
$matching=@($windows.GetEnumerator()|Where-Object { $_.Value -like '*DevTools*' -and $_.Value.Contains($suffix) })
if($matching.Count -eq 0){exit 2}
if($matching.Count -ne 1){throw 'Expected one local DevTools window for this test session'}
if($Action -eq 'close-devtools') {
  $handle=[IntPtr]$matching[0].Key
  [void][BBarTemplateDesktop]::PostMessage($handle,0x0010,[IntPtr]::Zero,[IntPtr]::Zero)
  $deadline=[DateTime]::UtcNow.AddSeconds(3)
  while([BBarTemplateDesktop]::IsWindow($handle) -and [DateTime]::UtcNow -lt $deadline){Start-Sleep -Milliseconds 50}
  if([BBarTemplateDesktop]::IsWindow($handle)){throw 'Local DevTools window did not close'}
}
@{handle=$matching[0].Key;title=$matching[0].Value;visible=$true}|ConvertTo-Json -Compress
