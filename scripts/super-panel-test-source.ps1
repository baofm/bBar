param([Parameter(Mandatory=$true)][string]$Directory)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms,System.Drawing,System.Web.Extensions
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing,System.Web.Extensions -TypeDefinition @'
using System;
using System.IO;
using System.Drawing;
using System.Windows.Forms;
using System.Collections.Specialized;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Web.Script.Serialization;
using System.Text;
public class PanelTestField : TextBox {
  public Action<int> MouseMessage;
  protected override void WndProc(ref Message message) {
    if(message.Msg==0x204||message.Msg==0x207||message.Msg==0x20B||message.Msg==0x205||message.Msg==0x208||message.Msg==0x20C)MouseMessage(message.Msg);
    if(message.Msg==0x7B)return;
    base.WndProc(ref message);
  }
}
public class PanelTestSource : Form {
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h,int cmd);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f,uint x,uint y,uint d,UIntPtr extra);
  [DllImport("user32.dll")] static extern void keybd_event(byte k,byte s,uint f,UIntPtr extra);
  [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
  delegate bool WindowCallback(IntPtr h,IntPtr state);
  [DllImport("user32.dll")] static extern bool EnumWindows(WindowCallback cb,IntPtr state);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint id);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,StringBuilder text,int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out Rect r);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h,ref Point p);
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr h,int index);
  [StructLayout(LayoutKind.Sequential)] struct Rect {public int left,top,right,bottom;}
  [StructLayout(LayoutKind.Sequential)] struct Point {public int X,Y; public Point(int x,int y){X=x;Y=y;}}
  readonly string root; readonly PanelTestField field=new PanelTestField(); readonly Timer timer=new Timer();
  readonly JavaScriptSerializer json=new JavaScriptSerializer(); readonly DataObject saved=new DataObject();
  string mode="text",file=""; int serial, copies, downs, ups; bool touched; uint own;
  readonly List<int> mouseMessages=new List<int>();
  public PanelTestSource(string directory) {
    root=directory;Text="bBar Super Panel Test Source";Bounds=new Rectangle(20,40,360,280);StartPosition=FormStartPosition.Manual;
    field.Multiline=true;field.Dock=DockStyle.Fill;field.BackColor=Color.FromArgb(12,34,56);field.ForeColor=Color.White;Controls.Add(field);
    var original=Clipboard.GetDataObject();
    if(original!=null)foreach(var f in original.GetFormats(false)){var value=original.GetData(f,false);if(value is Bitmap)value=((Bitmap)value).Clone();if(value!=null)saved.SetData(f,false,value);}
    field.MouseMessage=message=>{mouseMessages.Add(message);if(message==0x204||message==0x207||message==0x20B)downs++;else ups++;};
    field.KeyDown+=(s,e)=>{
      if(e.Control&&e.KeyCode==Keys.C&&!e.Alt&&!e.Shift){
        copies++;e.SuppressKeyPress=true;
        if(mode=="none")return;
        if(mode=="image"){using(var image=new Bitmap(32,24)){using(var graphics=Graphics.FromImage(image))graphics.Clear(Color.CornflowerBlue);Clipboard.SetImage(image);}}
        else if(mode=="files"){var files=new StringCollection();files.Add(file);Clipboard.SetFileDropList(files);}
        else if(field.SelectionLength>0)Clipboard.SetText(field.SelectedText);
        touched=true;own=GetClipboardSequenceNumber();
      }
    };
    FormClosed+=(s,e)=>{timer.Stop();if(touched&&GetClipboardSequenceNumber()==own)Clipboard.SetDataObject(saved,true);};
    timer.Interval=30;timer.Tick+=(s,e)=>Poll();timer.Start();
    Shown+=(s,e)=>File.WriteAllText(Path.Combine(root,"ready.json"),json.Serialize(new{handle=Handle.ToInt64().ToString()}));
  }
  void FocusSource() {
    ShowWindow(Handle,5);Activate();SetForegroundWindow(Handle);SetCursorPos(150,170);
    field.Focus();
  }
  void Poll() {
    string path=Path.Combine(root,"command-"+(serial+1)+".json");if(!File.Exists(path))return;
    Dictionary<string,object> command;
    try{command=json.Deserialize<Dictionary<string,object>>(File.ReadAllText(path));}catch(IOException){return;}catch(ArgumentException){return;}
    serial++;string id=(string)command["id"];
    try {
      string op=(string)command["op"];object result=true;
      if(op=="source"){
        mode=(string)command["mode"];file=command.ContainsKey("file")?(string)command["file"]:"";
        FocusSource();field.Text=command.ContainsKey("text")?(string)command["text"]:"";field.SelectAll();
      } else if(op=="focus"){keybd_event(0x1B,0,0,UIntPtr.Zero);keybd_event(0x1B,0,2,UIntPtr.Zero);FocusSource();mouse_event(2,0,0,0,UIntPtr.Zero);mouse_event(4,0,0,0,UIntPtr.Zero);}
      else if(op=="clipboard"){
        Clipboard.SetText((string)command["text"]);touched=true;own=GetClipboardSequenceNumber();
      } else if(op=="state"){
        touched=true;own=GetClipboardSequenceNumber();
        result=new{copies=copies,downs=downs,ups=ups,mouseMessages=mouseMessages.ToArray(),selected=field.SelectionLength,focused=field.Focused,textMatches=command.ContainsKey("text")&&Clipboard.ContainsText()&&Clipboard.GetText()==(string)command["text"],clipboardText=command.ContainsKey("readClipboard")&&Clipboard.ContainsText()?Clipboard.GetText():null};
      } else if(op=="windows") {
        uint process=Convert.ToUInt32(command["process"]);var windows=new List<object>();
        EnumWindows((h,state)=>{uint owner;GetWindowThreadProcessId(h,out owner);if(owner==process){var title=new StringBuilder(256);GetWindowText(h,title,256);Rect r;GetWindowRect(h,out r);windows.Add(new{handle=h.ToInt64(),title=title.ToString(),visible=IsWindowVisible(h),bounds=new{x=r.left,y=r.top,width=r.right-r.left,height=r.bottom-r.top},style=GetWindowLongPtr(h,-20).ToInt64()});}return true;},IntPtr.Zero);result=windows;
      } else if(op=="edge") {
        var area=Screen.PrimaryScreen.WorkingArea;SetCursorPos(area.Right-2,area.Bottom-2);
        result=new{x=area.Left,y=area.Top,right=area.Right,bottom=area.Bottom};
      } else if(op=="pointer") {
        var handle=new IntPtr(Convert.ToInt64(command["handle"]));uint owner;
        GetWindowThreadProcessId(handle,out owner);
        if(owner!=Convert.ToUInt32(command["process"]))throw new Exception("Pointer target is not the test host");
        var previous=SetThreadDpiAwarenessContext(new IntPtr(-4));
        try {
          double scale=GetDpiForWindow(handle)/96.0;
          var point=new Point((int)(Convert.ToDouble(command["x"])*scale),(int)(Convert.ToDouble(command["y"])*scale));
          ClientToScreen(handle,ref point);SetCursorPos(point.X,point.Y);System.Threading.Thread.Sleep(50);
          mouse_event(2,0,0,0,UIntPtr.Zero);
          try {
            System.Threading.Thread.Sleep(180);
            int dx=command.ContainsKey("dx")?Convert.ToInt32(command["dx"]):0,dy=command.ContainsKey("dy")?Convert.ToInt32(command["dy"]):0;
            for(int step=1;step<=10;step++){SetCursorPos(point.X+dx*step/10,point.Y+dy*step/10);System.Threading.Thread.Sleep(20);}
          } finally {mouse_event(4,0,0,0,UIntPtr.Zero);}
        } finally {SetThreadDpiAwarenessContext(previous);}
      } else if(op=="button") {
        string button=(string)command["button"];
        uint down=button=="right"?8u:button=="middle"?32u:128u,data=button=="back"?1u:button=="forward"?2u:0u;
        mouse_event((bool)command["down"]?down:down*2,0,0,data,UIntPtr.Zero);
      } else if(op=="trigger") {
        string button=(string)command["button"];
        int duration=command.ContainsKey("duration")?Convert.ToInt32(command["duration"]):30;
        if(button=="shortcut"){
          byte[] keys={0x11,0x12,0x10,0x79};foreach(byte key in keys)keybd_event(key,0,0,UIntPtr.Zero);
          System.Threading.Thread.Sleep(duration);Array.Reverse(keys);foreach(byte key in keys)keybd_event(key,0,2,UIntPtr.Zero);
        }else{
          uint down=button=="right"?8u:button=="middle"?32u:128u,up=down*2,data=button=="back"?1u:button=="forward"?2u:0u;
          mouse_event(down,0,0,data,UIntPtr.Zero);
          if(command.ContainsKey("move")){
            System.Threading.Thread.Sleep(50);
            for(int step=0;step<10;step++){mouse_event(1,6,2,0,UIntPtr.Zero);System.Threading.Thread.Sleep(Math.Max(1,(duration-50)/10));}
          }else System.Threading.Thread.Sleep(duration);
          mouse_event(up,0,0,data,UIntPtr.Zero);
        }
      } else if(op=="cursor")SetCursorPos(Convert.ToInt32(command["x"]),Convert.ToInt32(command["y"]));
      else if(op=="close"){
        File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,value=true}));Close();return;
      }else throw new Exception("Unknown test operation");
      File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,value=result}));
    }catch(Exception error){File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,error=error.Message}));}
  }
  [STAThread] public static void Run(string directory){Application.EnableVisualStyles();Application.Run(new PanelTestSource(directory));}
}
'@
[PanelTestSource]::Run($Directory)
