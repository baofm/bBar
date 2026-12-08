param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][long]$WindowHandle,
  [Parameter(Mandatory=$true)][string]$FilePath,
  [double]$X=330,
  [double]$Y=240,
  [switch]$CancelDrop,
  [int]$HoverMilliseconds=200
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
if ([IO.Path]::GetFileName((Get-Process -Id $ProcessId).Path) -ne 'bbar-test.exe') { throw 'Only an isolated test host is allowed' }
$sourcePath=(Resolve-Path -LiteralPath $FilePath).ProviderPath
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;
[ComVisible(true),Guid("00000121-0000-0000-C000-000000000046"),InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface ITestDropSource {
  [PreserveSig] int QueryContinueDrag([MarshalAs(UnmanagedType.Bool)] bool escape,uint keys);
  [PreserveSig] int GiveFeedback(uint effect);
}
[ComVisible(true),ClassInterface(ClassInterfaceType.None)]
public sealed class TestDropSource : ITestDropSource {
  public volatile bool Drop;
  public volatile bool Cancel;
  public uint AcceptedEffect;
  public int QueryContinueDrag(bool escape,uint keys) { return escape || Cancel ? 0x40101 : Drop ? 0x40100 : 0; }
  public int GiveFeedback(uint effect) { if(effect!=0)AcceptedEffect=effect;return 0x40102; }
}
public static class BBarFileDrop {
  [StructLayout(LayoutKind.Sequential)] public struct Point { public int x,y; }
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr window);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window,ref Point point);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr window,int index);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr window,IntPtr after,int x,int y,int width,int height,uint flags);
  [DllImport("ole32.dll")] static extern int OleInitialize(IntPtr reserved);
  [DllImport("ole32.dll")] static extern void OleUninitialize();
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern bool PostThreadMessage(uint thread,uint message,IntPtr first,IntPtr second);
  [DllImport("ole32.dll")] static extern int DoDragDrop(System.Runtime.InteropServices.ComTypes.IDataObject data,ITestDropSource source,uint allowed,out uint effect);
  public static uint Run(IntPtr window,uint process,string file,double x,double y,bool cancel,int hoverMilliseconds) {
    uint actual;GetWindowThreadProcessId(window,out actual);
    if(actual!=process||!IsWindowVisible(window))throw new Exception("Drop target must be a visible isolated window");
    SetThreadDpiAwarenessContext(new IntPtr(-4));var point=new Point{x=(int)(x*GetDpiForWindow(window)/96.0),y=(int)(y*GetDpiForWindow(window)/96.0)};
    ClientToScreen(window,ref point);
    bool topmost=(GetWindowLongPtr(window,-20).ToInt64()&8)!=0;
    Marshal.ThrowExceptionForHR(OleInitialize(IntPtr.Zero));
    try {
      SetWindowPos(window,new IntPtr(-1),0,0,0,0,0x13);
      var data=new DataObject(DataFormats.FileDrop,new string[]{file});var source=new TestDropSource();
      var thread=GetCurrentThreadId();
      SetCursorPos(point.x-5,point.y);
      var mover=new Thread(()=>{
        SetThreadDpiAwarenessContext(new IntPtr(-4));
        Thread.Sleep(200);
        for(int step=1;step<=10;step++){int currentX=point.x-5+step;SetCursorPos(currentX,point.y);PostThreadMessage(thread,0x200,new IntPtr(1),new IntPtr((point.y<<16)|(currentX&0xffff)));Thread.Sleep(80);}
        Thread.Sleep(hoverMilliseconds);source.Cancel=cancel;source.Drop=!cancel;SetCursorPos(point.x+1,point.y);PostThreadMessage(thread,0x202,IntPtr.Zero,new IntPtr((point.y<<16)|((point.x+1)&0xffff)));
      });
      mover.IsBackground=true;mover.Start();uint effect;
      int result=DoDragDrop((System.Runtime.InteropServices.ComTypes.IDataObject)data,source,1,out effect);
      mover.Join();Marshal.ThrowExceptionForHR(result);
      if(cancel) {
        if(result!=0x40101||source.AcceptedEffect==0)throw new Exception("Native OLE cancel did not leave an accepting target: result="+result+" accepted="+source.AcceptedEffect);
        return source.AcceptedEffect;
      }
      if(result!=0x40100||effect==0)throw new Exception("Native OLE drop was not accepted: result="+result+" effect="+effect);
      return effect;
    } finally {if(!topmost)SetWindowPos(window,new IntPtr(-2),0,0,0,0,0x13);OleUninitialize();}
  }
}
'@
$effect=[BBarFileDrop]::Run([IntPtr]$WindowHandle,[uint32]$ProcessId,$sourcePath,$X,$Y,$CancelDrop.IsPresent,$HoverMilliseconds)
[pscustomobject]@{targetWindow=$WindowHandle;file=$sourcePath;effect=$effect;cancelled=$CancelDrop.IsPresent} | ConvertTo-Json -Compress
