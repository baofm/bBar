param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][long]$WindowHandle,
  [Parameter(Mandatory=$true)][long]$MainWindowHandle,
  [ValidateSet('click','double-click')][string]$Action='click',
  [int]$PressMilliseconds=30,
  [int]$ClickIntervalMilliseconds=100
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
if ((Get-Process -Id $ProcessId).ProcessName -ne 'bbar-test') { throw 'Only the isolated test host is allowed' }
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;
public static class FloatingBallTiming {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window,out Rect rect);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
  public class Event { public string kind; public double ms; public bool visible; }
  public static Event[] Measure(uint process,IntPtr ball,IntPtr main,int clicks,int pressMs,int intervalMs) {
    foreach(var window in new[]{ball,main}) {
      uint actual; GetWindowThreadProcessId(window,out actual);
      if(actual!=process)throw new Exception("Both windows must belong to the specified process");
    }
    SetThreadDpiAwarenessContext(new IntPtr(-4));
    Rect bounds; GetWindowRect(ball,out bounds);
    SetCursorPos((bounds.left+bounds.right)/2,(bounds.top+bounds.bottom)/2);
    Thread.Sleep(100);
    var events=new List<Event>();
    var watch=Stopwatch.StartNew();
    bool visible=IsWindowVisible(main);
    Action<string> record=kind=>events.Add(new Event{kind=kind,ms=watch.Elapsed.TotalMilliseconds,visible=IsWindowVisible(main)});
    Action<int> observe=duration=>{
      var until=watch.Elapsed.TotalMilliseconds+duration;
      do {
        bool current=IsWindowVisible(main);
        if(current!=visible){record(current?"shown":"hidden");visible=current;}
        Thread.Sleep(1);
      }while(watch.Elapsed.TotalMilliseconds<until);
    };
    record("initial");
    for(int click=0;click<clicks;click++) {
      if(click>0)observe(intervalMs);
      record("down");mouse_event(2,0,0,0,UIntPtr.Zero);
      try {observe(pressMs);}
      finally {record("up");mouse_event(4,0,0,0,UIntPtr.Zero);}
    }
    observe(1100);
    return events.ToArray();
  }
}
'@
$clicks=1
if ($Action -eq 'double-click') { $clicks=2 }
[FloatingBallTiming]::Measure([uint32]$ProcessId,[IntPtr]$WindowHandle,[IntPtr]$MainWindowHandle,$clicks,$PressMilliseconds,$ClickIntervalMilliseconds) | ConvertTo-Json
