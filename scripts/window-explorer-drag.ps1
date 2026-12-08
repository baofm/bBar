param(
  [Parameter(Mandatory=$true)][string]$Folder,
  [ValidateSet('open','drag','close')][string]$Action='open',
  [string]$FileName,
  [int]$ProcessId,
  [long]$WindowHandle,
  [double]$X=400,
  [double]$Y=200
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
$folderPath=[System.IO.Path]::GetFullPath($Folder)
if (-not (Test-Path -LiteralPath $folderPath -PathType Container)) { throw 'Drag fixture folder does not exist' }
$shell=New-Object -ComObject Shell.Application
$ownershipPath=Join-Path $folderPath '.bbar-explorer-window.json'
function Find-TestExplorer {
  foreach ($window in $shell.Windows()) {
    if ([System.IO.Path]::GetFileName($window.FullName) -eq 'explorer.exe' -and $window.Document.Folder.Self.Path -eq $folderPath) { return $window }
  }
}
$explorer=Find-TestExplorer
$owned=if (Test-Path -LiteralPath $ownershipPath) { Get-Content -Raw -Encoding UTF8 -LiteralPath $ownershipPath | ConvertFrom-Json } else { $null }
if ($explorer -and (-not $owned -or [long]$explorer.HWND -ne [long]$owned.handle)) { throw 'Existing Explorer window is not owned by this test run' }
if ($Action -eq 'close') { if ($explorer) { $explorer.Quit() };exit }
if (-not $explorer) {
  if ($Action -ne 'open') { throw 'The dedicated fixture Explorer window is not open' }
  $previousHandles=@($shell.Windows() | ForEach-Object { [long]$_.HWND })
  Start-Process explorer.exe -ArgumentList ('/n,/separate,"{0}"' -f $folderPath) -WindowStyle Normal
  $deadline=[DateTime]::UtcNow.AddSeconds(10)
  while (-not $explorer -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 200;$explorer=Find-TestExplorer }
  if (-not $explorer) { throw 'Fixture Explorer window did not open' }
  if ($previousHandles -contains [long]$explorer.HWND) { throw 'Explorer reused an existing window; no drag or window close will be attempted' }
  [System.IO.File]::WriteAllText($ownershipPath,(@{handle=[long]$explorer.HWND;folder=$folderPath} | ConvertTo-Json),[System.Text.UTF8Encoding]::new($false))
}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class BBarExplorerDrag {
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int x,y; }
    [StructLayout(LayoutKind.Sequential)] public struct Mouse { public int x,y; public uint data,flags,time; public UIntPtr extra; }
    [StructLayout(LayoutKind.Explicit,Size=32)] public struct InputUnion { [FieldOffset(0)] public Mouse mouse; }
    [StructLayout(LayoutKind.Sequential)] public struct Input { public uint type; public InputUnion data; }
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window,IntPtr after,int x,int y,int width,int height,uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window,ref Point point);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern uint SendInput(uint count,Input[] input,int size);
    public static void Button(uint flags) {
        var input=new Input[1];input[0].data.mouse.flags=flags;
        if(SendInput(1,input,Marshal.SizeOf(typeof(Input)))!=1) throw new InvalidOperationException("Mouse input failed");
    }
    public static void Drag(int startX,int startY,int endX,int endY) {
        SetCursorPos(startX,startY);Thread.Sleep(100);Button(2);
        try {
            Thread.Sleep(150);
            for(var step=1;step<=30;step++) { SetCursorPos(startX+(endX-startX)*step/30,startY+(endY-startY)*step/30);Thread.Sleep(35); }
            Thread.Sleep(400);
        } finally { Button(4); }
    }
}
'@
[BBarExplorerDrag]::SetProcessDPIAware() | Out-Null
$explorerHandle=[IntPtr][long]$explorer.HWND
[BBarExplorerDrag]::SetWindowPos($explorerHandle,[IntPtr]::Zero,20,80,620,720,0x0014) | Out-Null
if ($Action -eq 'open') { [pscustomobject]@{handle=$explorerHandle.ToInt64();folder=$folderPath} | ConvertTo-Json -Compress;exit }
$target=[IntPtr]$WindowHandle
[uint32]$actualProcess=0
[BBarExplorerDrag]::GetWindowThreadProcessId($target,[ref]$actualProcess) | Out-Null
if ($actualProcess -ne $ProcessId) { throw 'Drop target does not belong to the isolated test host' }
$sourceFile=Join-Path $folderPath $FileName
if ([System.IO.Path]::GetDirectoryName([System.IO.Path]::GetFullPath($sourceFile)) -ne $folderPath -or -not (Test-Path -LiteralPath $sourceFile -PathType Leaf)) { throw 'Drag source must be an existing file directly inside the fixture folder' }
[BBarExplorerDrag]::SetWindowPos($target,[IntPtr]::Zero,700,80,0,0,0x0011) | Out-Null
[BBarExplorerDrag]::SetForegroundWindow($target) | Out-Null
$item=$explorer.Document.Folder.ParseName($FileName)
$explorer.Document.SelectItem($item,0x1D)
[BBarExplorerDrag]::SetForegroundWindow($explorerHandle) | Out-Null
if ([BBarExplorerDrag]::GetForegroundWindow() -ne $explorerHandle) {
  [BBarExplorerDrag]::SetCursorPos(90,105) | Out-Null
  [BBarExplorerDrag]::Button(2);[BBarExplorerDrag]::Button(4)
  $focusDeadline=[DateTime]::UtcNow.AddSeconds(1)
  while ([BBarExplorerDrag]::GetForegroundWindow() -ne $explorerHandle -and [DateTime]::UtcNow -lt $focusDeadline) { Start-Sleep -Milliseconds 40 }
}
if ([BBarExplorerDrag]::GetForegroundWindow() -ne $explorerHandle) { throw "Dedicated Explorer window could not receive foreground focus: expected $explorerHandle actual $([BBarExplorerDrag]::GetForegroundWindow())" }
Start-Sleep -Milliseconds 250
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$element=[System.Windows.Automation.AutomationElement]::FromHandle($explorerHandle)
$condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.SelectionItemPattern]::IsSelectedProperty,$true)
$selected=$element.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)
$matching=@($selected | Where-Object { $_.Current.Name -eq $FileName -or $_.Current.Name -eq [System.IO.Path]::GetFileNameWithoutExtension($FileName) })
if ($matching.Count -ne 1) { throw "Expected one selected Explorer file item, found $($matching.Count)" }
$bounds=$matching[0].Current.BoundingRectangle
$point=New-Object BBarExplorerDrag+Point
$scale=[BBarExplorerDrag]::GetDpiForWindow($target)/96.0
$point.x=[int]($X*$scale);$point.y=[int]($Y*$scale)
[BBarExplorerDrag]::ClientToScreen($target,[ref]$point) | Out-Null
$sourceX=[int]($bounds.X+[Math]::Min(80,$bounds.Width/2));$sourceY=[int]($bounds.Y+$bounds.Height/2)
[BBarExplorerDrag]::Drag($sourceX,$sourceY,$point.x,$point.y)
[pscustomobject]@{sourceWindow=$explorerHandle.ToInt64();targetWindow=$WindowHandle;sourceFile=$sourceFile;sourcePoint=@($sourceX,$sourceY);targetPoint=@($point.x,$point.y);sourceName=$matching[0].Current.Name} | ConvertTo-Json -Compress
