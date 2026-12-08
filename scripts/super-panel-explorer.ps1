param(
  [ValidateSet('open','focus','navigate','select','close','console')][string]$Action,
  [string]$Directory,
  [string]$ItemName,
  [long]$WindowHandle,
  [int]$ProcessId,
  [int]$ParentProcessId,
  [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class ExplorerPanelTest {
  [StructLayout(LayoutKind.Sequential)] public struct Coord { public short x,y; }
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public short left,top,right,bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct Info { public Coord size,cursor; public ushort attributes; public Rect window; public Coord maximum; }
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
  [DllImport("kernel32.dll")] static extern bool AttachConsole(uint pid);
  [DllImport("kernel32.dll")] static extern bool FreeConsole();
  [DllImport("kernel32.dll",CharSet=CharSet.Unicode)] static extern IntPtr CreateFile(string path,uint access,uint share,IntPtr security,uint mode,uint flags,IntPtr template);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll")] static extern bool GetConsoleScreenBufferInfo(IntPtr handle,out Info info);
  [DllImport("kernel32.dll",CharSet=CharSet.Unicode)] static extern bool ReadConsoleOutputCharacter(IntPtr handle,StringBuilder text,uint count,Coord start,out uint read);
  public static string Read(uint pid) {
    FreeConsole();
    if(!AttachConsole(pid))throw new Exception("Cannot attach to test console");
    IntPtr handle=CreateFile("CONOUT$",0x80000000,3,IntPtr.Zero,3,0,IntPtr.Zero);
    try {
      Info info;if(!GetConsoleScreenBufferInfo(handle,out info))throw new Exception("Cannot read console info");
      int length=Math.Min(65536,info.size.x*(info.cursor.y+1));
      var text=new StringBuilder(length);uint read;
      if(!ReadConsoleOutputCharacter(handle,text,(uint)length,new Coord(),out read))throw new Exception("Cannot read console text");
      return text.ToString();
    } finally {CloseHandle(handle);FreeConsole();}
  }
}
'@
if ($Action -eq 'console') {
  $process = Get-CimInstance Win32_Process -Filter "ProcessId=$ProcessId"
  if (!$process -or $process.ParentProcessId -ne $ParentProcessId -or $process.Name -notin @('cmd.exe','powershell.exe')) { throw 'Not a test-host terminal child' }
  [IO.File]::WriteAllText($OutputPath,[ExplorerPanelTest]::Read($ProcessId),[Text.UTF8Encoding]::new($false))
  exit
}
$shell = New-Object -ComObject Shell.Application
if ($Action -eq 'open') {
  $before = @($shell.Windows() | ForEach-Object { $_.HWND })
  $shell.Explore($Directory)
  $deadline = [DateTime]::UtcNow.AddSeconds(15)
  do {
    $window = @($shell.Windows() | Where-Object { $_.HWND -notin $before -and $_.Document.Folder.Self.Path -eq $Directory }) | Select-Object -First 1
    if ($window) { @{handle=[long]$window.HWND;directory=$window.Document.Folder.Self.Path} | ConvertTo-Json -Compress; exit }
    Start-Sleep -Milliseconds 100
  } while ([DateTime]::UtcNow -lt $deadline)
  throw 'New test Explorer window did not appear'
}
$window = @($shell.Windows() | Where-Object { $_.HWND -eq $WindowHandle }) | Select-Object -First 1
if (!$window) { throw 'Test Explorer window no longer exists' }
if ($Action -eq 'close') { $window.Quit(); exit }
if ($Action -eq 'select') {
  $item = $window.Document.Folder.ParseName($ItemName)
  if (!$item) { throw 'Test selection does not exist' }
  $window.Document.SelectItem($item, 29)
  @{selected=$item.Path} | ConvertTo-Json -Compress
  exit
}
if ($Action -eq 'navigate') {
  $window.Navigate2($Directory)
  $deadline = [DateTime]::UtcNow.AddSeconds(10)
  while ($window.Document.Folder.Self.Path -ne $Directory) {
    if ([DateTime]::UtcNow -gt $deadline) { throw 'Explorer navigation timed out' }
    Start-Sleep -Milliseconds 100
  }
} else {
  [ExplorerPanelTest]::keybd_event(18,0,0,[UIntPtr]::Zero)
  [ExplorerPanelTest]::SetForegroundWindow([IntPtr]$WindowHandle) | Out-Null
  [ExplorerPanelTest]::keybd_event(18,0,2,[UIntPtr]::Zero)
}
@{handle=[long]$window.HWND;directory=$window.Document.Folder.Self.Path} | ConvertTo-Json -Compress
