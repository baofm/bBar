param([Parameter(Mandatory=$true)][string]$Directory)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Windows.Forms,System.Drawing,System.Web.Extensions
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing,System.Web.Extensions -TypeDefinition @'
using System;
using System.IO;
using System.Drawing;
using System.Windows.Forms;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Web.Script.Serialization;
public class DesktopReceiver : Form {
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint dx,uint dy,uint data,UIntPtr extra);
  [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
  readonly string root; readonly TextBox field=new TextBox(); readonly Timer timer=new Timer();
  readonly JavaScriptSerializer json=new JavaScriptSerializer();
  readonly DataObject saved=new DataObject(); uint ownSequence; bool touched; int sequence; string[] dropped=new string[0];
  public DesktopReceiver(string root) {
    this.root=root; Text="bBar SDK 专用接收窗口"; Bounds=new Rectangle(20,40,360,280); StartPosition=FormStartPosition.Manual;
    field.Multiline=true;field.Dock=DockStyle.Fill;field.AllowDrop=true;field.BackColor=Color.FromArgb(12,34,56);field.ForeColor=Color.White;Controls.Add(field);
    var original=Clipboard.GetDataObject();
    if(original!=null)foreach(var format in original.GetFormats(false)){var value=original.GetData(format,false);if(value is Bitmap)value=((Bitmap)value).Clone();if(value!=null)saved.SetData(format,false,value);}
    field.DragEnter+=(s,e)=>{if(e.Data.GetDataPresent(DataFormats.FileDrop))e.Effect=DragDropEffects.Copy;};
    field.DragDrop+=(s,e)=>{dropped=(string[])e.Data.GetData(DataFormats.FileDrop);};
    FormClosed+=(s,e)=>{timer.Stop();mouse_event(4,0,0,0,UIntPtr.Zero);if(touched&&GetClipboardSequenceNumber()==ownSequence)Clipboard.SetDataObject(saved,true);};
    timer.Interval=40;timer.Tick+=(s,e)=>Poll();timer.Start();
    Shown+=(s,e)=>File.WriteAllText(Path.Combine(root,"ready.json"),json.Serialize(new{handle=Handle.ToInt64().ToString()}));
  }
  void Poll() {
    string file=Path.Combine(root,"command-"+(sequence+1)+".json");if(!File.Exists(file))return;
    Dictionary<string,object> command;
    try{command=json.Deserialize<Dictionary<string,object>>(File.ReadAllText(file));}catch(IOException){return;}catch(ArgumentException){return;}
    string id=(string)command["id"];sequence++;
    try{
      string op=(string)command["op"];object result=null;
      if(op=="focus"){Show();Activate();SetForegroundWindow(Handle);SetCursorPos(150,170);mouse_event(2,0,0,0,UIntPtr.Zero);mouse_event(4,0,0,0,UIntPtr.Zero);field.Focus();result=true;}
      else if(op=="clear"){field.Clear();dropped=new string[0];result=true;}
      else if(op=="state"){result=new{text=field.Text,dropped=dropped,focused=field.Focused,foreground=GetForegroundWindow()==Handle};}
      else if(op=="checkClipboard"){
        touched=true;ownSequence=GetClipboardSequenceNumber();
        string expected=command.ContainsKey("text")?(string)command["text"]:null;
        var image=Clipboard.ContainsImage()?Clipboard.GetImage():null;
        result=new{textMatches=expected!=null&&Clipboard.ContainsText()&&Clipboard.GetText()==expected,files=Clipboard.ContainsFileDropList()?Clipboard.GetFileDropList().Count:0,imageWidth=image==null?0:image.Width,imageHeight=image==null?0:image.Height};
        if(image!=null)image.Dispose();
      }
      else if(op=="press"){SetCursorPos(Convert.ToInt32(command["x"]),Convert.ToInt32(command["y"]));mouse_event(2,0,0,0,UIntPtr.Zero);result=true;}
      else if(op=="shortcut"){SendKeys.SendWait("^%+{F9}");result=true;}
      else if(op=="drop"){SetCursorPos(150,170);System.Threading.Thread.Sleep(300);mouse_event(4,0,0,0,UIntPtr.Zero);result=true;}
      else if(op=="close"){File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,value=true}));Close();return;}
      else throw new InvalidOperationException("Unknown operation");
      File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,value=result}));
    }catch(Exception error){File.WriteAllText(Path.Combine(root,"response-"+id+".json"),json.Serialize(new{id=id,error=error.Message}));}
  }
  [STAThread] public static void Run(string directory){Application.EnableVisualStyles();Application.Run(new DesktopReceiver(directory));}
}
'@
[DesktopReceiver]::Run($Directory)
