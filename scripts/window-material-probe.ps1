param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][long]$WindowHandle,
  [Parameter(Mandatory=$true)][string]$OutputDirectory,
  [ValidateSet('capture','backdrop','solid','acrylic')][string]$Action='capture'
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Drawing,System.Windows.Forms
Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Windows.Forms;
public static class MaterialProbe {
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window,out Rect rect);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window,IntPtr after,int x,int y,int width,int height,uint flags);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window,uint attribute,out int value,uint size);
 [DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(IntPtr window,uint attribute,ref int value,uint size);
 public static int Attribute(IntPtr window,uint attribute) { int value; var result=DwmGetWindowAttribute(window,attribute,out value,4); if(result!=0)throw new Exception("DWM read failed: "+result);return value; }
 // Sample the two sides of the red/blue fixture, inside the window border.
 // A stale solid DWM brush has almost no contrast even when attribute 38 is 3.
 public static double BackdropContrast(Bitmap bitmap) {
  double left=0,right=0;int count=0;
  for(var y=100;y<bitmap.Height-50;y+=4)for(var x=20;x<40;x+=2) {
   var l=bitmap.GetPixel(x,y);var r=bitmap.GetPixel(bitmap.Width-x,y);
   left+=l.R-l.B;right+=r.R-r.B;count++;
  }
  return count==0?0:(left-right)/count;
 }
}
public class MaterialBackdrop : Form {
 public bool Swapped;
 public MaterialBackdrop() { DoubleBuffered=true;FormBorderStyle=FormBorderStyle.None;ShowInTaskbar=false;StartPosition=FormStartPosition.Manual;Text="bBar acrylic verification backdrop"; }
 protected override void OnPaint(PaintEventArgs e) {
  base.OnPaint(e);
  var left=Swapped?Color.FromArgb(25,96,232):Color.FromArgb(230,72,72);
  var right=Swapped?Color.FromArgb(230,72,72):Color.FromArgb(25,96,232);
  using(var brush=new SolidBrush(left))e.Graphics.FillRectangle(brush,0,0,Width/2,Height);
  using(var brush=new SolidBrush(right))e.Graphics.FillRectangle(brush,Width/2,0,Width,Height);
  using(var brush=new SolidBrush(Color.FromArgb(110,255,255,255)))for(var x=0;x<Width;x+=32)e.Graphics.FillRectangle(brush,x,0,8,Height);
 }
}
'@
[MaterialProbe]::SetProcessDPIAware() | Out-Null
$handle=[IntPtr]$WindowHandle
[uint32]$owner=0
[MaterialProbe]::GetWindowThreadProcessId($handle,[ref]$owner) | Out-Null
if($owner -ne $ProcessId){throw 'Window does not belong to the expected process'}
$directory=[IO.Path]::GetFullPath($OutputDirectory)
[IO.Directory]::CreateDirectory($directory) | Out-Null
if($Action -eq 'solid' -or $Action -eq 'acrylic'){
  $value=if($Action -eq 'solid'){1}else{3}
  if([MaterialProbe]::DwmSetWindowAttribute($handle,38,[ref]$value,4) -ne 0){throw 'Cannot set backdrop for isolated fallback verification'}
  exit
}
if($Action -eq 'backdrop'){
  $form=[MaterialBackdrop]::new()
  $form.Bounds=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $timer=[System.Windows.Forms.Timer]::new();$timer.Interval=100
  $timer.add_Tick({
    if(Test-Path -LiteralPath (Join-Path $directory 'stop')){$form.Close();return}
    $swapped=Test-Path -LiteralPath (Join-Path $directory 'swap')
    if($swapped -ne $form.Swapped){$form.Swapped=$swapped;$form.Invalidate()}
    [MaterialProbe]::SetWindowPos($form.Handle,$handle,0,0,0,0,0x53) | Out-Null
  })
  $form.add_Shown({$timer.Start();[IO.File]::WriteAllText((Join-Path $directory 'ready'),'ready');[MaterialProbe]::SetForegroundWindow($handle) | Out-Null})
  try{[System.Windows.Forms.Application]::Run($form)}finally{$timer.Dispose();$form.Dispose()}
  exit
}
$rect=[MaterialProbe+Rect]::new()
[MaterialProbe]::SetCursorPos(20,20) | Out-Null
[MaterialProbe]::GetWindowRect($handle,[ref]$rect) | Out-Null
$bitmap=[System.Drawing.Bitmap]::new($rect.right-$rect.left,$rect.bottom-$rect.top)
$graphics=[System.Drawing.Graphics]::FromImage($bitmap)
try{
  $graphics.CopyFromScreen($rect.left,$rect.top,0,0,$bitmap.Size)
  $bitmap.Save((Join-Path $directory 'window.png'),[System.Drawing.Imaging.ImageFormat]::Png)
  $metadata=[pscustomobject]@{processId=$ProcessId;handle=$WindowHandle;backdrop=[MaterialProbe]::Attribute($handle,38);corner=[MaterialProbe]::Attribute($handle,33);dark=[MaterialProbe]::Attribute($handle,20);foreground=[MaterialProbe]::GetForegroundWindow().ToInt64();left=$rect.left;top=$rect.top;width=$bitmap.Width;height=$bitmap.Height;backdropContrast=[MaterialProbe]::BackdropContrast($bitmap)}
  $json=$metadata | ConvertTo-Json
  [IO.File]::WriteAllText((Join-Path $directory 'native.json'),$json,[Text.UTF8Encoding]::new($false))
  $json
}finally{$graphics.Dispose();$bitmap.Dispose()}
