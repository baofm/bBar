param([Parameter(Mandatory=$true)][int]$ProcessId,[ValidateSet('open','outside','state','escape','key','click','screenshot')][string]$Action='state',[int]$Index=0,[int]$Key=0,[string]$OutputPath)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class TrayOverflowTest {
 public delegate bool Callback(IntPtr h,IntPtr p);
 [StructLayout(LayoutKind.Sequential)] public struct Rect {public int left,top,right,bottom;}
 [StructLayout(LayoutKind.Sequential)] public struct IconId {public uint size;public IntPtr window;public uint id;public Guid guid;}
 [StructLayout(LayoutKind.Sequential)] public struct Gui {public uint size,flags;public IntPtr active,focus,capture,menuOwner,moveSize,caret;public Rect caretRect;}
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback,IntPtr state);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h,StringBuilder s,int n);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
 [DllImport("user32.dll")] public static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
 [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint thread,ref Gui gui);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h,uint message,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr menu);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetMenuString(IntPtr menu,uint index,StringBuilder s,int n,uint flags);
 [DllImport("user32.dll")] public static extern uint GetMenuState(IntPtr menu,uint index,uint flags);
 [DllImport("user32.dll")] public static extern bool GetMenuItemRect(IntPtr window,IntPtr menu,uint index,out Rect rect);
 [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref IconId icon,out Rect rect);
 public static IntPtr Find(string name,uint pid=0) {
  IntPtr found=IntPtr.Zero;
  EnumWindows((h,p)=>{uint owner;GetWindowThreadProcessId(h,out owner);if(pid!=0&&owner!=pid)return true;var text=new StringBuilder(256);GetClassName(h,text,256);if(text.ToString()!=name)return true;found=h;return false;},IntPtr.Zero);
  return found;
 }
 public static Rect IconRect(uint pid) {
  var target=Find("tray_icon_app",pid);
  if(target==IntPtr.Zero)throw new Exception("Test tray icon not found");
  var icon=new IconId{size=(uint)Marshal.SizeOf(typeof(IconId)),window=target,id=2};Rect rect;Marshal.ThrowExceptionForHR(Shell_NotifyIconGetRect(ref icon,out rect));return rect;
 }
 public static uint Flags() {var gui=new Gui{size=(uint)Marshal.SizeOf(typeof(Gui))};GetGUIThreadInfo(0,ref gui);return gui.flags;}
 public static void Press(byte key) {keybd_event(key,0,0,UIntPtr.Zero);keybd_event(key,0,2,UIntPtr.Zero);}
 public static void Click(Rect rect,bool right) {SetCursorPos((rect.left+rect.right)/2,(rect.top+rect.bottom)/2);mouse_event(right?8u:2u,0,0,0,UIntPtr.Zero);mouse_event(right?16u:4u,0,0,0,UIntPtr.Zero);}
}
'@
[TrayOverflowTest]::SetProcessDPIAware() | Out-Null
function Overflow {
 $overflow=[TrayOverflowTest]::Find('TopLevelWindowForOverflowXamlIsland')
 if($overflow -eq [IntPtr]::Zero){$overflow=[TrayOverflowTest]::Find('NotifyIconOverflowWindow')}
 return $overflow
}
function MenuWindow { return [TrayOverflowTest]::Find('#32768',[uint32]$ProcessId) }
if($Action -eq 'open') {
 if(-not [TrayOverflowTest]::IsWindowVisible((Overflow))) {
  $root=[System.Windows.Automation.AutomationElement]::FromHandle([TrayOverflowTest]::Find('Shell_TrayWnd'))
  $hiddenLabel=-join (0x663e,0x793a,0x9690,0x85cf,0x7684,0x56fe,0x6807 | ForEach-Object {[char]$_})
  $button=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) | Where-Object {$_.Current.Name -eq $hiddenLabel -or $_.Current.Name -match 'hidden icons|Hidden icon menu'} | Select-Object -First 1
  if(-not $button){throw 'Hidden icons button not found'}
  $bounds=$button.Current.BoundingRectangle
  $rect=[TrayOverflowTest+Rect]::new();$rect.left=$bounds.Left;$rect.top=$bounds.Top;$rect.right=$bounds.Right;$rect.bottom=$bounds.Bottom
  [TrayOverflowTest]::Click($rect,$false)
  Start-Sleep -Milliseconds 600
 }
 if(-not [TrayOverflowTest]::IsWindowVisible((Overflow))){throw 'Overflow did not open'}
 [TrayOverflowTest]::Click([TrayOverflowTest]::IconRect([uint32]$ProcessId),$true)
 Start-Sleep -Milliseconds 500
}
if($Action -eq 'outside') {[TrayOverflowTest]::SetCursorPos(400,400) | Out-Null;Start-Sleep -Milliseconds 1200}
$menuWindow=MenuWindow
if($Action -in @('escape','key','click','screenshot') -and -not [TrayOverflowTest]::IsWindowVisible($menuWindow)){throw 'Isolated native menu is not visible'}
if($Action -eq 'escape'){[TrayOverflowTest]::Press(0x1b);Start-Sleep -Milliseconds 150}
if($Action -eq 'key'){[TrayOverflowTest]::Press([byte]$Key);Start-Sleep -Milliseconds 150}
if($Action -eq 'click') {
 $menu=[TrayOverflowTest]::SendMessage($menuWindow,0x01e1,[IntPtr]::Zero,[IntPtr]::Zero)
 $rect=[TrayOverflowTest+Rect]::new()
 if(-not [TrayOverflowTest]::GetMenuItemRect([IntPtr]::Zero,$menu,[uint32]$Index,[ref]$rect)){throw 'Menu item rect unavailable'}
 [TrayOverflowTest]::Click($rect,$false)
 Start-Sleep -Milliseconds 200
}
if($Action -eq 'screenshot') {
 $rect=[TrayOverflowTest+Rect]::new();[TrayOverflowTest]::GetWindowRect($menuWindow,[ref]$rect) | Out-Null
 $bitmap=[Drawing.Bitmap]::new($rect.right-$rect.left,$rect.bottom-$rect.top);$graphics=[Drawing.Graphics]::FromImage($bitmap)
 try {$graphics.CopyFromScreen($rect.left,$rect.top,0,0,$bitmap.Size);$bitmap.Save($OutputPath,[Drawing.Imaging.ImageFormat]::Png)} finally {$graphics.Dispose();$bitmap.Dispose()}
}
$menuWindow=MenuWindow
$items=@()
$bounds=$null
if([TrayOverflowTest]::IsWindowVisible($menuWindow)) {
 $rect=[TrayOverflowTest+Rect]::new();[TrayOverflowTest]::GetWindowRect($menuWindow,[ref]$rect) | Out-Null
 $scale=[TrayOverflowTest]::GetDpiForWindow($menuWindow)/96.0
 $bounds=[pscustomobject]@{width=($rect.right-$rect.left)/$scale;height=($rect.bottom-$rect.top)/$scale;scale=$scale}
 $menu=[TrayOverflowTest]::SendMessage($menuWindow,0x01e1,[IntPtr]::Zero,[IntPtr]::Zero)
 $items=@(for($i=0;$i -lt [TrayOverflowTest]::GetMenuItemCount($menu);$i++) {
  $label=[Text.StringBuilder]::new(256);[TrayOverflowTest]::GetMenuString($menu,[uint32]$i,$label,256,0x400) | Out-Null
  $itemRect=[TrayOverflowTest+Rect]::new();[TrayOverflowTest]::GetMenuItemRect([IntPtr]::Zero,$menu,[uint32]$i,[ref]$itemRect) | Out-Null
  $state=[TrayOverflowTest]::GetMenuState($menu,[uint32]$i,0x400)
  [pscustomobject]@{index=$i;label=$label.ToString();enabled=($state -band 3) -eq 0;separator=($state -band 0x800) -ne 0;height=($itemRect.bottom-$itemRect.top)/$scale}
 })
}
[pscustomobject]@{overflowVisible=[TrayOverflowTest]::IsWindowVisible((Overflow));menuVisible=[TrayOverflowTest]::IsWindowVisible($menuWindow);flags=[TrayOverflowTest]::Flags();bounds=$bounds;items=$items} | ConvertTo-Json -Depth 4 -Compress
