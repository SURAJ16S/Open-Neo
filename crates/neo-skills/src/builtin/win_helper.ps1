# Neo's Windows helper: one long-lived PowerShell process for everything that needs Windows
# APIs. Prints READY, then answers one JSON request line with one JSON line.
#   {"cmd":"screen","mode":"auto|ocr|screen"}  text of the front window (UI Automation, then OCR)
#   {"cmd":"media","action":"play|pause|toggle|next|previous|stop|now"}
#   {"cmd":"brightness","action":"get|set|up|down","value":50}   built-in display (laptop panel)
#   {"cmd":"volume","action":"get|set|up|down|mute|unmute","value":30}
#   {"cmd":"window","action":"list|focus|minimize|maximize|restore|close|minimize_all|show_desktop","target":"chrome"}
#   {"cmd":"status"}   battery, CPU, memory, busiest apps
#   {"cmd":"camera"}   cameras Windows can see
#   {"cmd":"camera_capture","path":"C:\\x.jpg"|"inline":true,"max_width":1280,"keep":true}   one webcam frame; {"close":true} ends the session
#   {"cmd":"screenshot","mode":"screen|window","path":"C:\\x.png","max_width":0,"clipboard":true}
#   {"cmd":"input","action":"type|keys|scroll","text":"...","keys":"ctrl+s","direction":"down","amount":3,"target":"notepad"}
#   {"cmd":"ui","action":"elements|click|focus","name":"Save","target":"notepad"}   UI Automation: list or press controls by name
#   {"cmd":"locate","target":"chrome"}  where a window is   {"cmd":"arrange","how":"left|right|maximize|center|top|bottom","target":"chrome"}
#   {"cmd":"app_type","app":"notepad","text":"hello","submit":false}   open the app if needed, focus its text area, type (Calculator: keypad, returns the display)
#   {"cmd":"edit","op":"state|apply|undo|find|save_as"}   exact edits: see edit.rs
#   {"cmd":"erase","what":"typed|character|word|line|all|text","count":2,"text":"hello","with":"replacement"}   only inside a text box
#   {"cmd":"ui","action":"click","nth":2,"kind":"video|link|result|button|tab|item"}   {"cmd":"ui","action":"click","number":5}
#   {"cmd":"numbers","action":"show|hide"}   number labels over everything clickable
#   {"cmd":"find_app","name":"obs"}  {"cmd":"open_prep","name":"notepad","new":false}  {"cmd":"open_wait","name":"notepad"}
#   {"cmd":"clipboard_set","text":"..."}
#   {"cmd":"clipboard"}
# Env: NEO_SCREEN_SKIP (pids of Neo's own windows, never read or touched).
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Runtime.WindowsRuntime
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class NeoWin {
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  public static string ClassOf(IntPtr h) { var s = new StringBuilder(128); GetClassName(h, s, 128); return s.ToString(); }
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetDpiForSystem();
  // How much Windows enlarges this window itself (an older app on a 125% display: 1.25).
  public static double Stretch(IntPtr h) { try { uint w = GetDpiForWindow(h); return w == 0 ? 1.0 : (double)GetDpiForSystem() / w; } catch { return 1.0; } }
  // A console by its window class: a PowerShell script can show an ordinary window too.
  public static bool IsTerminal(IntPtr h) { var s = new StringBuilder(128); GetClassName(h, s, 128); var c = s.ToString(); return c == "ConsoleWindowClass" || c == "CASCADIA_HOSTING_WINDOW_CLASS" || c == "mintty" || c == "PseudoConsoleWindow"; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetLastActivePopup(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  public static void Key(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); keybd_event(vk, 0, 2, UIntPtr.Zero); }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  // Windows only lets the foreground app hand focus away. Joining its input queue for a moment
  // lifts that lock without any keystroke (a tapped Alt key would put many apps in menu mode,
  // turning what Neo types next into menu shortcuts). The Alt tap stays as a last resort.
  public static bool Focus(IntPtr h) {
    if (IsIconic(h)) ShowWindow(h, 9);
    int pid; uint fgThread = (uint)GetWindowThreadProcessId(GetForegroundWindow(), out pid), me = GetCurrentThreadId();
    bool attached = fgThread != 0 && fgThread != me && AttachThreadInput(me, fgThread, true);
    BringWindowToTop(h); bool ok = SetForegroundWindow(h);
    if (attached) AttachThreadInput(me, fgThread, false);
    if (!ok || GetForegroundWindow() != h) { Key(0x12); ok = SetForegroundWindow(h); }
    if (GetForegroundWindow() != h) SwitchToThisWindow(h, true);
    return ok;
  }
  [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr h, bool alt);
  // A browser that opened behind a maximized window stops drawing, and sometimes doesn't notice when it
  // is brought forward: the page stays blank. Refreshing the window frame (no move, no resize, no
  // flicker) makes it look again.
  [DllImport("user32.dll", EntryPoint = "SetWindowPos")] static extern bool SetPos(IntPtr h, IntPtr after, int x, int y, int w, int ht, uint flags);
  public static void Nudge(IntPtr h) { SetPos(h, IntPtr.Zero, 0, 0, 0, 0, 0x4037); }
  // Last resort: Windows always activates a window that is being restored. It comes back as it was,
  // maximized included.
  public static void Bounce(IntPtr h) { ShowWindow(h, 6); ShowWindow(h, 9); SetForegroundWindow(h); }
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int s);
  public struct RECT { public int L, T, R, B; }
  public static List<IntPtr> Candidates() { return Windows(false); }
  public static List<IntPtr> Windows(bool withMinimized) {
    var list = new List<IntPtr>();
    EnumWindows((h, p) => {
      if (!IsWindowVisible(h) || (!withMinimized && IsIconic(h))) return true;
      if ((GetWindowLong(h, -20) & 0x80) != 0) return true;
      int cloaked; if (DwmGetWindowAttribute(h, 14, out cloaked, 4) == 0 && cloaked != 0) return true;
      var sb = new StringBuilder(256); GetWindowText(h, sb, 256); if (sb.Length == 0) return true;
      RECT r; GetWindowRect(h, out r); if (!IsIconic(h) && (r.R - r.L < 120 || r.B - r.T < 80)) return true;
      list.Add(h); return true; }, IntPtr.Zero);
    return list;
  }
}
'@
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class NeoInput {
  [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
  [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }
  [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] i, int size);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hgt, uint flags);
  static void Send(INPUT[] a) { SendInput((uint)a.Length, a, Marshal.SizeOf(typeof(INPUT))); }
  static INPUT Key(ushort vk, ushort scan, uint flags) { var i = new INPUT(); i.type = 1; i.u.ki.vk = vk; i.u.ki.scan = scan; i.u.ki.flags = flags; return i; }
  public static void Vk(ushort vk, bool up, bool ext) { Send(new[] { Key(vk, 0, (up ? 2u : 0u) | (ext ? 1u : 0u)) }); }
  // slow: Notepad reads letters sent in a burst wrongly ("you" became "ou.").
  public static void Text(string s) { Text(s, false); }
  public static void Text(string s, bool slow) {
    var home = Hold != IntPtr.Zero ? Hold : GetForegroundWindow();
    var l = new List<INPUT>();
    foreach (char c in s) {
      if (c == '\r') continue;
      if (c == '\n') { l.Add(Key(0x0D, 0, 0)); l.Add(Key(0x0D, 0, 2)); continue; }
      if (c == '\t') { l.Add(Key(0x09, 0, 0)); l.Add(Key(0x09, 0, 2)); continue; }
      l.Add(Key(0, c, 4)); l.Add(Key(0, c, 6));
      if (l.Count >= (slow ? 2 : 80)) { Same(home); Send(l.ToArray()); l.Clear(); if (slow) { var w = System.Diagnostics.Stopwatch.StartNew(); while (w.ElapsedMilliseconds < 5) System.Threading.Thread.SpinWait(200); } else System.Threading.Thread.Sleep(4); }
    }
    if (l.Count > 0) { Same(home); Send(l.ToArray()); }
  }
  // The window this request works in. The user may switch windows at any moment: what is left must
  // not go to the new one.
  public static IntPtr Hold;
  static void Same(IntPtr home) { if (GetForegroundWindow() != home) throw new Exception("another window came to the front, so I stopped typing. Check the text"); }
  public static void StillThere() { if (Hold != IntPtr.Zero) Same(Hold); }
  static INPUT Mouse(uint flags, uint data) { var i = new INPUT(); i.type = 0; i.u.mi.flags = flags; i.u.mi.data = data; return i; }
  public static void Click(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(40); Send(new[] { Mouse(2, 0), Mouse(4, 0) }); }
  public static void RightClick(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(40); Send(new[] { Mouse(8, 0), Mouse(16, 0) }); }
  public static void DoubleClick(int x, int y) { Click(x, y); System.Threading.Thread.Sleep(90); Send(new[] { Mouse(2, 0), Mouse(4, 0) }); }
  public static void Wheel(int x, int y, int delta, bool horizontal) { SetCursorPos(x, y); Send(new[] { Mouse(horizontal ? 0x1000u : 0x800u, unchecked((uint)delta)) }); }
}
'@
Add-Type @'
using System; using System.Runtime.InteropServices;
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
  int f(); int g(); int h(); int i();
  int SetMasterVolumeLevelScalar(float level, Guid ctx);
  int j();
  int GetMasterVolumeLevelScalar(out float level);
  int k(); int l(); int m(); int n();
  int SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, Guid ctx);
  int GetMute(out bool mute);
}
[StructLayout(LayoutKind.Sequential)] public struct PropKey { public Guid fmt; public int pid; }
[StructLayout(LayoutKind.Sequential)] public struct PropVar { public ushort vt; ushort a, b, c; public IntPtr p; IntPtr q; }
[Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPropertyStore { int GetCount(out int n); int GetAt(int i, out PropKey k); [PreserveSig] int GetValue(ref PropKey k, out PropVar v); }
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
  int Activate(ref Guid id, int ctx, int p, out IAudioEndpointVolume v);
  int OpenPropertyStore(int access, out IPropertyStore s);
  int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
}
[Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollection { int GetCount(out int n); int Item(int i, out IMMDevice d); }
// Not documented by Microsoft, but it is what the sound page itself uses to change the default.
[Guid("F8679F50-850A-41CF-9C72-430F290290C8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPolicyConfig {
  int a(); int b(); int c(); int d(); int e(); int f(); int g(); int h(); int i(); int j();
  [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, int role);
}
[ComImport, Guid("870AF99C-171D-4F9E-AF0D-E63DF40C2BC9")] class PolicyConfigCom { }
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator { int EnumAudioEndpoints(int flow, int states, out IMMDeviceCollection c); [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice d); }
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumeratorCom { }
public static class NeoAudio {
  static IAudioEndpointVolume V() { return V(0, 1); }
  static IAudioEndpointVolume V(int flow, int role) {
    var e = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom(); IMMDevice d;
    Marshal.ThrowExceptionForHR(e.GetDefaultAudioEndpoint(flow, role, out d));
    var id = typeof(IAudioEndpointVolume).GUID; IAudioEndpointVolume v;
    Marshal.ThrowExceptionForHR(d.Activate(ref id, 23, 0, out v)); return v;
  }
  public static float Level { get { float x; Marshal.ThrowExceptionForHR(V().GetMasterVolumeLevelScalar(out x)); return x; }
                              set { Marshal.ThrowExceptionForHR(V().SetMasterVolumeLevelScalar(Math.Max(0f, Math.Min(1f, value)), Guid.Empty)); } }
  public static bool Muted { get { bool m; Marshal.ThrowExceptionForHR(V().GetMute(out m)); return m; }
                             set { Marshal.ThrowExceptionForHR(V().SetMute(value, Guid.Empty)); } }
  // Windows has one microphone for calls and one for everything else; often the same one.
  public static bool MicMuted { get { foreach (var r in new[] { 0, 2 }) { bool m; Marshal.ThrowExceptionForHR(V(1, r).GetMute(out m)); if (!m) return false; } return true; }
                                set { foreach (var r in new[] { 0, 2 }) Marshal.ThrowExceptionForHR(V(1, r).SetMute(value, Guid.Empty)); } }
  static string Id(IMMDevice d) { string s; d.GetId(out s); return s; }
  public static string Current { get { IMMDevice d; var e = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom(); return e.GetDefaultAudioEndpoint(0, 1, out d) == 0 ? Id(d) : ""; } }
  // Connected speakers and headphones: id, name, id, name, ...
  public static string[] Outputs() {
    var e = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom(); IMMDeviceCollection c; int n;
    e.EnumAudioEndpoints(0, 1, out c); c.GetCount(out n);
    var all = new System.Collections.Generic.List<string>();
    for (int i = 0; i < n; i++) {
      IMMDevice d; IPropertyStore s; PropVar v; c.Item(i, out d); d.OpenPropertyStore(0, out s);
      var k = new PropKey { fmt = new Guid("A45C254E-DF1C-4EFD-8020-67D146A850E0"), pid = 14 };
      all.Add(Id(d)); all.Add(s.GetValue(ref k, out v) == 0 && v.vt == 31 ? Marshal.PtrToStringUni(v.p) : "unnamed device");
    }
    return all.ToArray();
  }
  public static void Use(string id) { var p = (IPolicyConfig)new PolicyConfigCom(); foreach (var r in new[] { 0, 1, 2 }) Marshal.ThrowExceptionForHR(p.SetDefaultEndpoint(id, r)); }
}
[StructLayout(LayoutKind.Sequential)] public struct BinInfo { public int size; public long bytes; public long items; }
public static class NeoSys {
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern int SHQueryRecycleBinW(string root, ref BinInfo b);
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern int SHEmptyRecycleBinW(IntPtr h, string root, uint flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, IntPtr w, string l, uint f, uint ms, out IntPtr r);
  public static BinInfo Bin() { var b = new BinInfo(); b.size = Marshal.SizeOf(typeof(BinInfo)); Marshal.ThrowExceptionForHR(SHQueryRecycleBinW(null, ref b)); return b; }
  public static void EmptyBin() { Marshal.ThrowExceptionForHR(SHEmptyRecycleBinW(IntPtr.Zero, null, 7)); }
  public static void ThemeChanged() { IntPtr r; SendMessageTimeoutW((IntPtr)0xffff, 0x1A, IntPtr.Zero, "ImmersiveColorSet", 2, 500, out r); }
}
'@
[void][NeoWin]::SetProcessDPIAware()  # real pixels, so captures cover the whole window
Add-Type -ReferencedAssemblies UIAutomationClient, UIAutomationTypes, WindowsBase @'
using System; using System.Collections.Generic; using System.Threading; using System.Windows.Automation;
// Finds controls within a time limit. A table with hundreds of rows can take minutes to list in full,
// so when the quick search runs out of time, walk the window level by level and keep what was found.
public static class NeoTree {
  public static bool Slow;
  public static AutomationElement[] Find(AutomationElement root, Condition cond, int[] types, CacheRequest cr, bool off, bool skipFull, int ms) {
    AutomationElement[] full = null; Slow = skipFull;
    if (!skipFull) {
      Exception err = null;
      var t = new Thread(() => { try { using (cr.Activate()) { var c = root.FindAll(TreeScope.Descendants, cond); var a = new AutomationElement[c.Count]; c.CopyTo(a, 0); full = a; } } catch (ThreadAbortException) { } catch (Exception e) { err = e; } });
      t.IsBackground = true; t.Start();
      if (t.Join(ms)) { if (err != null) throw err; return full ?? new AutomationElement[0]; }
      t.Abort(); Slow = true;
    }
    var found = new List<AutomationElement>(); var want = new HashSet<int>(types);
    var end = DateTime.UtcNow.AddMilliseconds(Math.Min(ms, 1500));
    var w = new Thread(() => { try { Walk(root, want, cr, off, end, found); } catch { } });
    w.IsBackground = true; w.Start(); if (!w.Join(Math.Min(ms, 1500) + 300)) w.Abort();
    lock (found) return found.ToArray();
  }
  static void Walk(AutomationElement root, HashSet<int> want, CacheRequest cr, bool off, DateTime end, List<AutomationElement> found) {
    var q = new Queue<AutomationElement>(); q.Enqueue(root); var w = TreeWalker.ControlViewWalker;
    while (q.Count > 0 && DateTime.UtcNow < end) {
      var p = q.Dequeue(); int hidden = 0, n = 0;
      // At most 60 children of one parent, so a long table can't use up the time for everything else.
      for (var e = w.GetFirstChild(p, cr); e != null && n < 60 && hidden < 20 && DateTime.UtcNow < end; e = w.GetNextSibling(e, cr)) {
        n++; if (e.Cached.IsOffscreen) { hidden++; if (!off) continue; }
        if (want.Contains(e.Cached.ControlType.Id)) lock (found) found.Add(e);
        q.Enqueue(e);
      }
    }
  }
}
'@
$script:slowWin = @{}  # windows whose full search timed out once
# Classic desktop controls (WinForms, Win32) are described by a provider table that PowerShell only
# accepts after one search has run; without it every button in those apps is a nameless pane.
try {
  $null = [Windows.Automation.AutomationElement]::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition)
  Add-Type -AssemblyName UIAutomationClientsideProviders
  [Windows.Automation.ClientSettings]::RegisterClientSideProviders([UIAutomationClientsideProviders.UIAutomationClientSideProviders]::ClientSideProviderDescriptionTable)
} catch { }
$max = 6000
$skip = @($env:NEO_SCREEN_SKIP -split ',' | Where-Object { $_ } | ForEach-Object { [int]$_ })
$skipNames = @('ShellExperienceHost', 'SearchHost', 'StartMenuExperienceHost', 'TextInputHost')

function Read-Uia($h) {
  $t = [Diagnostics.Stopwatch]::StartNew()
  $el = [Windows.Automation.AutomationElement]::FromHandle($h)
  $parts = New-Object Collections.Generic.List[string]; $seen = @{}; $len = 0
  $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
  $stack = New-Object Collections.Stack; $stack.Push($el); $n = 0
  $kinds = 'ControlType.Text','ControlType.Edit','ControlType.Document','ControlType.Hyperlink','ControlType.ListItem','ControlType.DataItem','ControlType.Header','ControlType.HeaderItem','ControlType.TreeItem','ControlType.TabItem','ControlType.MenuItem','ControlType.Button'
  while ($stack.Count -gt 0 -and $n -lt 4000 -and $len -lt $max -and $t.ElapsedMilliseconds -lt 3000) {
    $e = $stack.Pop(); $n++
    try {
      $ct = $e.Current.ControlType.ProgrammaticName; $txt = $null; $p = $null
      if ($ct -eq 'ControlType.Document' -or $ct -eq 'ControlType.Edit') {
        if ($e.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { $txt = $p.DocumentRange.GetText($max) }
        elseif ($e.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $txt = $p.Current.Value }
      }
      if (-not $txt -and $kinds -contains $ct) { $txt = $e.Current.Name }
      if ($txt) {
        $txt = $txt.Trim()
        if ($txt.Length -gt 1 -and -not $seen.ContainsKey($txt)) { $seen[$txt] = 1; $parts.Add($txt); $len += $txt.Length + 1 }
      }
      if ($ct -ne 'ControlType.Document' -or -not $txt) {
        $kids = New-Object Collections.Generic.List[object]; $c = $walker.GetFirstChild($e)
        while ($null -ne $c -and $kids.Count -lt 400 -and $t.ElapsedMilliseconds -lt 3000) { $kids.Add($c); $c = $walker.GetNextSibling($c) }
        for ($i = $kids.Count - 1; $i -ge 0; $i--) { $stack.Push($kids[$i]) }
      }
    } catch { }
  }
  return ($parts -join "`n")
}

function Read-Ocr($l, $t, $w, $hgt) {
  $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
  $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics, ContentType = WindowsRuntime]
  $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  function Await($op, [Type]$ty) { $task = $asTask.MakeGenericMethod($ty).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
  $bmp = New-Object Drawing.Bitmap $w, $hgt
  [Drawing.Graphics]::FromImage($bmp).CopyFromScreen($l, $t, 0, 0, $bmp.Size)
  $ms = New-Object IO.MemoryStream; $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Bmp); $bmp.Dispose()
  $ras = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
  $ws = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForWrite($ras); $ws.Write($ms.ToArray(), 0, $ms.Length); $ws.Flush(); $ras.Seek(0)
  $dec = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($ras)) ([Windows.Graphics.Imaging.BitmapDecoder])
  $sbm = Await ($dec.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
  $ocr = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
  if ($null -eq $ocr) { throw 'no Windows OCR language installed' }
  $res = Await ($ocr.RecognizeAsync($sbm)) ([Windows.Media.Ocr.OcrResult])
  return (($res.Lines | ForEach-Object Text) -join "`n")
}

Add-Type -AssemblyName System.Windows.Forms
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$asTask0 = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function AwaitOp($op, [Type]$ty) { $task = $asTask0.MakeGenericMethod($ty).Invoke($null, @($op)); $task.Wait(5000) | Out-Null; $task.Result }

$asTaskAction = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' })[0]
function AwaitAction($op, [int]$ms = 15000) {
  $t = $asTaskAction.Invoke($null, @($op)); [void]$t.Wait($ms)
  if (-not $t.IsCompleted) { throw 'timed out' }
  if ($t.IsFaulted) { throw $t.Exception.InnerException.Message }
}

# Save a bitmap as PNG or JPEG (by extension), optionally scaled down to max_width. Disposes it.
function Save-Image([Drawing.Bitmap]$bmp, [string]$path, [int]$maxw) {
  if ($maxw -gt 0 -and $bmp.Width -gt $maxw) {
    $h = [int]($bmp.Height * $maxw / $bmp.Width); $small = New-Object Drawing.Bitmap $bmp, $maxw, $h; $bmp.Dispose(); $bmp = $small
  }
  [void](New-Item -ItemType Directory -Force -Path (Split-Path $path))
  $fmt = if ($path -match '\.jpe?g$') { [Drawing.Imaging.ImageFormat]::Jpeg } else { [Drawing.Imaging.ImageFormat]::Png }
  $bmp.Save($path, $fmt); $r = @{ path = $path; width = $bmp.Width; height = $bmp.Height }; $bmp.Dispose(); $r
}

function Do-Screenshot($req) {
  if ($req.mode -eq 'window') {
    $w = User-Windows $false | Select-Object -First 1
    if ($null -eq $w) { throw 'no window to capture' }
    $r = New-Object NeoWin+RECT; [void][NeoWin]::GetWindowRect($w.h, [ref]$r)
    $x = $r.L; $y = $r.T; $wd = $r.R - $r.L; $ht = $r.B - $r.T; $what = $w.title
  } else {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $x = $b.X; $y = $b.Y; $wd = $b.Width; $ht = $b.Height; $what = 'the screen'
  }
  $bmp = New-Object Drawing.Bitmap $wd, $ht
  [Drawing.Graphics]::FromImage($bmp).CopyFromScreen($x, $y, 0, 0, $bmp.Size)
  if ($req.clipboard) { [Windows.Forms.Clipboard]::SetImage($bmp) }
  $res = Save-Image $bmp $req.path ([int]$req.max_width); $res.of = $what; $res
}

$script:mc = $null; $script:prevThumb = $null
function Close-Camera { if ($script:mc) { try { $script:mc.Dispose() } catch { } ; $script:mc = $null; $script:prevThumb = $null } }
function Open-Camera {
  if ($script:mc) { return }
  $null = [Windows.Media.Capture.MediaCapture, Windows.Media.Capture, ContentType = WindowsRuntime]
  $null = [Windows.Media.Capture.MediaCaptureInitializationSettings, Windows.Media.Capture, ContentType = WindowsRuntime]
  $mc = New-Object Windows.Media.Capture.MediaCapture
  $st = New-Object Windows.Media.Capture.MediaCaptureInitializationSettings
  $st.StreamingCaptureMode = 2  # video only: no microphone
  try { AwaitAction ($mc.InitializeAsync($st)) } catch { $mc.Dispose(); throw ("couldn't open the camera (" + $_.Exception.Message + "). It may be blocked in Windows privacy settings, covered by a camera shutter, or in use by another app.") }
  $script:mc = $mc
  Start-Sleep -Milliseconds 900  # let auto-exposure settle
}

# One frame from the webcam. With "path" it is saved there; with "inline" it comes back as base64
# JPEG and touches no disk. "keep" leaves the camera open for the next frame (live camera);
# otherwise it is closed again. "close" only closes. Returns a motion score (0-255) against the
# previous kept frame, so a live watcher can skip describing an unchanged scene.
function Do-CameraCapture($req) {
  if ($req.close) { Close-Camera; return @{ closed = $true } }
  $null = [Windows.Media.MediaProperties.ImageEncodingProperties, Windows.Media.MediaProperties, ContentType = WindowsRuntime]
  $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
  try {
    Open-Camera
    $ras = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
    AwaitAction ($script:mc.CapturePhotoToStreamAsync([Windows.Media.MediaProperties.ImageEncodingProperties]::CreateJpeg(), $ras))
    [void]$ras.Seek(0)
    $ms = New-Object IO.MemoryStream; [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($ras).CopyTo($ms)
    $bmp = New-Object Drawing.Bitmap $ms
    $motion = 255
    if ($req.keep) {
      $th = New-Object Drawing.Bitmap $bmp, 24, 24; $cur = New-Object 'int[]' 576
      for ($y = 0; $y -lt 24; $y++) { for ($x = 0; $x -lt 24; $x++) { $c = $th.GetPixel($x, $y); $cur[$y * 24 + $x] = [int](($c.R + $c.G + $c.B) / 3) } }
      $th.Dispose()
      if ($script:prevThumb) { $sum = 0; for ($i = 0; $i -lt 576; $i++) { $sum += [Math]::Abs($cur[$i] - $script:prevThumb[$i]) }; $motion = [Math]::Round($sum / 576, 1) }
      $script:prevThumb = $cur
    }
    $maxw = [int]$req.max_width
    if ($maxw -gt 0 -and $bmp.Width -gt $maxw) { $h = [int]($bmp.Height * $maxw / $bmp.Width); $small = New-Object Drawing.Bitmap $bmp, $maxw, $h; $bmp.Dispose(); $bmp = $small }
    if ($req.inline) {
      $out = New-Object IO.MemoryStream; $bmp.Save($out, [Drawing.Imaging.ImageFormat]::Jpeg)
      $r = @{ b64 = [Convert]::ToBase64String($out.ToArray()); width = $bmp.Width; height = $bmp.Height; motion = $motion }; $bmp.Dispose(); $r
    } else {
      $r = Save-Image $bmp $req.path 0; $r.motion = $motion; $r
    }
  } finally { if (-not $req.keep) { Close-Camera } }
}

function Win-Info($h) {
  $sb = New-Object Text.StringBuilder 512; [void][NeoWin]::GetWindowText($h, $sb, 512)
  $p = 0; [void][NeoWin]::GetWindowThreadProcessId($h, [ref]$p)
  @{ h = $h; title = $sb.ToString(); pid = $p; app = (Get-Process -Id $p -ErrorAction SilentlyContinue).ProcessName }
}
# A debug build of Neo has a console window, which must never be taken for the user's terminal.
function Is-Neo-Console($w) { ($w.title -match '\\neo(-desktop)?\.exe') -and ($w.app -match '^(WindowsTerminal|cmd|conhost|OpenConsole|powershell|pwsh)$') }
# Windows the user owns, front to back, without Neo's own and shell surfaces.
function User-Windows([bool]$withMin) {
  foreach ($h in [NeoWin]::Windows($withMin)) {
    $w = Win-Info $h
    if ($skip -contains $w.pid -or $skipNames -contains $w.app -or (Is-Neo-Console $w)) { continue }
    $w
  }
}
$appNames = @{ 'chrome' = 'chrome'; 'google chrome' = 'chrome'; 'browser' = 'chrome'; 'edge' = 'msedge'; 'vs code' = 'Code'; 'vscode' = 'Code'; 'code' = 'Code';
  'visual studio code' = 'Code'; 'terminal' = 'WindowsTerminal'; 'file explorer' = 'explorer'; 'explorer' = 'explorer'; 'files' = 'explorer';
  'spotify' = 'Spotify'; 'notepad' = 'Notepad'; 'calculator' = 'CalculatorApp'; 'settings' = 'SystemSettings'; 'camera' = 'WindowsCamera'; 'cursor' = 'Cursor';
  'microsoft edge' = 'msedge'; 'firefox' = 'firefox'; 'word' = 'WINWORD'; 'excel' = 'EXCEL'; 'powerpoint' = 'POWERPNT'; 'outlook' = 'OUTLOOK'; 'teams' = 'ms-teams';
  'task manager' = 'Taskmgr'; 'paint' = 'mspaint'; 'discord' = 'Discord'; 'slack' = 'slack'; 'command prompt' = 'cmd'; 'windows terminal' = 'WindowsTerminal' }
function Find-Window([string]$target) {
  $t = ($target.Trim().ToLower() -replace '^(the|my) ', '' -replace ' (app|window|application|program)$', '').Trim(); $proc = $appNames[$t]
  if (-not $t) { return $null }
  $all = @(User-Windows $true)
  # "The browser" is whichever one was used last, not always Chrome.
  if ($t -in @('browser', 'web browser', 'internet')) { $m = $all | Where-Object { $browsers -contains $_.app } | Select-Object -First 1; if ($m) { return $m } }
  if ($proc) { $m = $all | Where-Object { $_.app -eq $proc } | Select-Object -First 1; if ($m) { return $m } }
  $m = $all | Where-Object { $_.app -and $_.app.ToLower() -eq $t } | Select-Object -First 1; if ($m) { return $m }
  $m = $all | Where-Object { $_.title.ToLower().Contains($t) -or ($_.app -and $_.app.ToLower().Contains($t)) } | Select-Object -First 1; if ($m) { return $m }
  # Said or heard slightly wrong ("spotfy"): one letter off in the app name or a title word.
  $all | Where-Object { $a = $_.app; ($a -and (Edit-Close $a.ToLower() $t)) -or @($_.title.ToLower() -split '\W+' | Where-Object { Edit-Close $_ $t }).Count -gt 0 } | Select-Object -First 1
}

function Do-Screen($req) {
  $mode = if ($req.mode) { $req.mode } else { 'auto' }
  if ($mode -eq 'screen') {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $out = @{ title = 'Whole screen'; app = ''; method = 'ocr'; text = (Read-Ocr $b.X $b.Y $b.Width $b.Height) }
  } else {
    $w = User-Windows $false | Select-Object -First 1
    if ($null -eq $w) { throw 'no window to read' }
    $text = ''; $method = 'uia'
    if ($mode -ne 'ocr') { $text = Read-Uia $w.h }
    if ($text.Length -lt 200) {
      $r = New-Object NeoWin+RECT; [void][NeoWin]::GetWindowRect($w.h, [ref]$r)
      $o = Read-Ocr $r.L $r.T ($r.R - $r.L) ($r.B - $r.T)
      if ($o.Length -gt $text.Length) { $text = $o; $method = 'ocr' }
    }
    $out = @{ title = $w.title; app = $w.app; method = $method; text = $text }
    if ($mode -eq 'auto') {
      try {  # what can be pressed, where the cursor is, what is selected, and what else is open
        $root = [Windows.Automation.AutomationElement]::FromHandle($w.h); $seen = @{}; $c = New-Object System.Collections.ArrayList
        foreach ($e in (Ui-Elements $root 400)) {
          if ($c.Count -ge 30) { break }
          $n = ('' + $e.name).Trim(); if ($n.Length -lt 2 -or $n.Length -gt 60 -or $e.type -in @('Document', 'ListItem', 'DataItem') -or $seen.ContainsKey($n)) { continue }
          $seen[$n] = 1; [void]$c.Add($n + ' (' + $e.type.ToLower() + ')')
        }
        $out.controls = @($c)
        $f = Focused
        if ($f -and -not $f.Current.IsPassword) { $out.cursor_in = ($f.Current.Name + ' (' + $f.Current.ControlType.ProgrammaticName.Replace('ControlType.', '').ToLower() + ')').Trim()
          $p = $null; if ($f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { $sel = -join ($p.GetSelection() | ForEach-Object { $_.GetText(800) }); if ($sel) { $out.selected_text = $sel } } }
        $out.also_open = @(User-Windows $true | Where-Object { $_.h -ne $w.h } | Select-Object -First 6 | ForEach-Object { $_.title })
      } catch { }
    }
  }
  if ($out.text.Length -gt $max) { $out.text = $out.text.Substring(0, $max) }
  $out
}

function Do-Media($req) {
  $mgr = AwaitOp ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
  $s = $mgr.GetCurrentSession()
  $a = $req.action
  if ($null -ne $s) {
    $ok = switch ($a) {
      'play' { AwaitOp ($s.TryPlayAsync()) ([bool]) }
      'pause' { AwaitOp ($s.TryPauseAsync()) ([bool]) }
      'toggle' { AwaitOp ($s.TryTogglePlayPauseAsync()) ([bool]) }
      'next' { AwaitOp ($s.TrySkipNextAsync()) ([bool]) }
      'previous' { AwaitOp ($s.TrySkipPreviousAsync()) ([bool]) }
      'stop' { AwaitOp ($s.TryStopAsync()) ([bool]) }
      default { $true }
    }
    if ($a -ne 'now') { Start-Sleep -Milliseconds 350 }  # let the player update its state
    $p = AwaitOp ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
    return @{ session = $true; done = [bool]$ok; app = $s.SourceAppUserModelId; title = $p.Title; artist = $p.Artist;
              status = $s.GetPlaybackInfo().PlaybackStatus.ToString() }
  }
  if ($a -eq 'now') { return @{ session = $false } }
  # No player has told Windows about itself. The play/pause key toggles, so 'pause' uses Stop: it must
  # never start music.
  $vk = @{ play = 0xB3; pause = 0xB2; toggle = 0xB3; next = 0xB0; previous = 0xB1; stop = 0xB2 }[$a]
  [NeoWin]::Key([byte]$vk)
  @{ session = $false; done = $true; via = 'media key' }
}

function Do-Brightness($req) {
  $mon = Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $mon) { throw "this display can't be dimmed by software (an external monitor? use its own buttons), or it has no brightness control" }
  $before = [int]$mon.CurrentBrightness; $step = if ($req.value) { [int]$req.value } else { 10 }
  $target = switch ($req.action) { 'set' { [int]$req.value } 'up' { $before + $step } 'down' { $before - $step } default { $before } }
  $target = [Math]::Max(0, [Math]::Min(100, $target))
  if ($req.action -ne 'get') {
    $m = Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods | Select-Object -First 1
    Invoke-CimMethod -InputObject $m -MethodName WmiSetBrightness -Arguments @{ Timeout = [uint32]1; Brightness = [byte]$target } | Out-Null
  }
  $now = $before
  for ($i = 0; $i -lt 15; $i++) {  # the panel fades; wait until it reaches the target
    if ($req.action -ne 'get') { Start-Sleep -Milliseconds 120 }
    $now = [int](Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness | Select-Object -First 1).CurrentBrightness
    if ($now -eq $target -or $req.action -eq 'get') { break }
  }
  @{ before = $before; level = $now }
}

function Do-Volume($req) {
  $before = [Math]::Round([NeoAudio]::Level * 100); $step = if ($req.value) { [int]$req.value } else { 10 }
  switch ($req.action) {
    'set' { [NeoAudio]::Level = [float]$req.value / 100; [NeoAudio]::Muted = $false }
    'up' { [NeoAudio]::Level = ($before + $step) / 100; [NeoAudio]::Muted = $false }
    'down' { [NeoAudio]::Level = ($before - $step) / 100 }
    'mute' { [NeoAudio]::Muted = $true }
    'unmute' { [NeoAudio]::Muted = $false }
  }
  @{ before = $before; level = [Math]::Round([NeoAudio]::Level * 100); muted = [NeoAudio]::Muted }
}

function Do-SoundOutput($req) {
  if ($req.device) { [NeoAudio]::Use([string]$req.device); for ($i = 0; $i -lt 10 -and [NeoAudio]::Current -ne $req.device; $i++) { Start-Sleep -Milliseconds 100 } }
  $o = [NeoAudio]::Outputs(); $d = @(for ($i = 0; $i -lt $o.Length; $i += 2) { @{ id = $o[$i]; name = $o[$i + 1] } })
  @{ devices = $d; current = [NeoAudio]::Current }
}
function Do-RecycleBin($req) {
  if ($req.action -eq 'empty') { [NeoSys]::EmptyBin() }
  $b = [NeoSys]::Bin(); @{ items = $b.items; mb = [Math]::Round($b.bytes / 1MB, 1) }
}
# Windows has no command for these, so flip the switch on its own Settings page and read it back.
$script:pages = @{
  night_light = @('nightlight', '_BlueLight_ManualToggleO(n|ff)_Button$')
  do_not_disturb = @('notifications', '_QuietHours_MuteNotification_Enabled_ToggleSwitch$')
  energy_saver = @('powersleep', '_EnergySaverAlwaysOn_ToggleSwitch$')
}
function Settings-Windows { @([Windows.Automation.AutomationElement]::RootElement.FindAll('Children', (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ClassNameProperty, 'ApplicationFrameWindow')))) }
function Find-In-Settings([string]$re, $type) {
  $c = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
  foreach ($w in Settings-Windows) { foreach ($e in $w.FindAll('Descendants', $c)) { if ($e.Current.AutomationId -match $re) { return @{ win = $w; el = $e } } } }
}
function Switch-State($el) {
  $p = $null
  if ($el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { if ($p.Current.ToggleState -eq 'On') { 'on' } else { 'off' } }
  elseif ($el.Current.AutomationId -match 'ToggleOff') { 'on' } else { 'off' }  # its button says "Turn off now"
}
function Page-Switch([string]$what, [string]$want) {
  $page, $re = $script:pages[$what]; $button = [Windows.Automation.ControlType]::Button
  $had = @(Settings-Windows | ForEach-Object { $_.Current.NativeWindowHandle })
  Start-Process ('ms-settings:' + $page)
  $sw = [Diagnostics.Stopwatch]::StartNew(); $f = $null; $opened = $false
  while (-not $f -and $sw.ElapsedMilliseconds -lt 10000) {
    Start-Sleep -Milliseconds 250
    try {
      if ($what -eq 'energy_saver' -and -not $opened) {
        # Its switch is inside a folded section.
        $t = Find-In-Settings '_EnergySaver_ValueTextBlock$' ([Windows.Automation.ControlType]::Text)
        if ($t) {
          $g = [Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($t.el)
          $b = $g.FindFirst('Descendants', (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'EntityItemButton')))
          $x = $null
          if ($b -and $b.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$x)) { $x.Expand(); $opened = $true }
          elseif ($b -and $b.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$x)) { if ($x.Current.ToggleState -ne 'On') { $x.Toggle() }; $opened = $true }
        }
      }
      $f = Find-In-Settings $re $button
    } catch { $f = $null }  # the page was still being built
  }
  if (-not $f) { throw 'I opened the Windows page for it, but could not find the switch. You can change it there' }
  $before = Switch-State $f.el; $now = $before
  if ($want -and $want -ne $before) {
    $p = $null
    if (-not $f.el.Current.IsEnabled) { throw 'Windows has that switch greyed out right now' }
    if ($f.el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $p.Toggle() }
    else { $f.el.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }
    $sw.Restart()
    while ($now -ne $want -and $sw.ElapsedMilliseconds -lt 5000) {
      Start-Sleep -Milliseconds 250
      try { $n = Find-In-Settings $re $button; if ($n) { $now = Switch-State $n.el } } catch { }
    }
  }
  # Leave a Settings window the user already had open.
  if ($had -notcontains $f.win.Current.NativeWindowHandle) { try { $f.win.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() } catch { } }
  @{ before = $before; state = $now }
}
function Do-Switch($req) {
  $want = [string]$req.state; $onoff = { param($x) if ($x) { 'on' } else { 'off' } }
  if ($req.what -eq 'dark_mode') {
    $k = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    $get = { & $onoff ((Get-ItemProperty $k -ErrorAction SilentlyContinue).AppsUseLightTheme -eq 0) }
    $before = & $get
    if ($want -and $want -ne $before) {
      foreach ($n in 'AppsUseLightTheme', 'SystemUsesLightTheme') { Set-ItemProperty $k $n ([int]($want -eq 'off')) -Type DWord }
      [NeoSys]::ThemeChanged()
    }
    return @{ before = $before; state = (& $get) }
  }
  if ($req.what -eq 'microphone') {
    $before = & $onoff (-not [NeoAudio]::MicMuted)
    if ($want -and $want -ne $before) { [NeoAudio]::MicMuted = ($want -eq 'off') }
    return @{ before = $before; state = (& $onoff (-not [NeoAudio]::MicMuted)) }
  }
  Page-Switch ([string]$req.what) $want
}

function Win-State($h) { if ([NeoWin]::IsIconic($h)) { 'minimized' } elseif ([NeoInput]::IsZoomed($h)) { 'maximized' } else { 'normal' } }
# Ask for a state, then look whether the window really took it; some apps only obey the title-bar command.
function Set-Win-State($h, [string]$want) {
  $ok = { $st = Win-State $h; if ($want -eq 'shown') { $st -ne 'minimized' } else { $st -eq $want } }
  $show = switch ($want) { 'minimized' { 6 } 'maximized' { 3 } default { 9 } }
  $sc = switch ($want) { 'minimized' { 0xF020 } 'maximized' { 0xF030 } default { 0xF120 } }
  for ($try = 0; $try -lt 2; $try++) {
    if ($try -eq 0) { [void][NeoWin]::ShowWindow($h, $show) } else { [void][NeoWin]::PostMessage($h, 0x112, [IntPtr]$sc, [IntPtr]::Zero) }
    for ($i = 0; $i -lt 12; $i++) { if (& $ok) { return $true }; Start-Sleep -Milliseconds 60 }
  }
  $false
}
$script:lastMin = $null  # what Neo minimized last, so "bring it back" knows what "it" is
function Do-Window($req) {
  $a = $req.action
  if ($a -eq 'list') { return @{ windows = @(User-Windows $true | Select-Object -First 20 | ForEach-Object { @{ title = $_.title; app = $_.app } }) } }
  if ($a -eq 'minimize_all') { (New-Object -ComObject Shell.Application).MinimizeAll(); $script:minSet = $null; return @{ done = $true } }
  if ($a -eq 'restore_all' -and $script:minSet) {  # what "minimize everything except" put away; Windows' own undo doesn't know about it
    $n = 0; $set = @($script:minSet); [array]::Reverse($set); $script:minSet = $null
    foreach ($h in $set) { if ([NeoWin]::IsWindow($h) -and [NeoWin]::IsIconic($h)) { [void][NeoWin]::ShowWindow($h, 9); $n++ } }
    return @{ done = $true; count = $n }
  }
  if ($a -eq 'restore_all') { (New-Object -ComObject Shell.Application).UndoMinimizeALL(); return @{ done = $true } }
  if ($a -eq 'next') {  # the window used before this one
    $vis = @(User-Windows $false); $w = if ($vis.Count -gt 1) { $vis[1] } else { User-Windows $true | Where-Object { [NeoWin]::IsIconic($_.h) } | Select-Object -First 1 }
    if ($null -eq $w) { throw 'there is no other window to switch to' }
    [void](Raise $w); return @{ done = $true; title = $w.title; app = $w.app }
  }
  if ($a -eq 'minimize_others') {
    $keep = if ($req.target) { Bring-To-Front $req.target } else { User-Windows $false | Select-Object -First 1 }
    if ($null -eq $keep) { throw 'no window is open' }
    $n = 0; $set = @(); foreach ($o in @(User-Windows $false)) { if ($o.h -ne $keep.h) { [void][NeoWin]::ShowWindow($o.h, 6); $set += $o.h; $n++ } }
    $script:minSet = $set
    try { [void](Raise $keep) } catch { }
    return @{ done = $true; title = $keep.title; app = $keep.app; count = $n }
  }
  if ($a -eq 'show_desktop') { (New-Object -ComObject Shell.Application).ToggleDesktop(); return @{ done = $true } }
  $w = if ($req.target) { Find-Window $req.target }
    elseif ($a -eq 'restore' -and $script:lastMin -and [NeoWin]::IsWindow($script:lastMin) -and [NeoWin]::IsIconic($script:lastMin)) { Win-Info $script:lastMin }
    else { User-Windows $false | Select-Object -First 1 }
  if ($null -eq $w -and $a -eq 'restore' -and -not $req.target) { $w = User-Windows $true | Where-Object { [NeoWin]::IsIconic($_.h) } | Select-Object -First 1 }
  if ($null -eq $w) { if ($req.target) { throw ("no open window matches '" + $req.target + "'") } else { throw 'no window is open' } }
  if ($a -eq 'close') {
    [void][NeoWin]::PostMessage($w.h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)  # WM_CLOSE: the app may ask to save
    $gone = $false
    for ($i = 0; $i -lt 25 -and -not $gone; $i++) { Start-Sleep -Milliseconds 100; $gone = -not [NeoWin]::IsWindow($w.h) -or -not [NeoWin]::IsWindowVisible($w.h) }
    $how = 'asked it to close'
    if (-not $gone) {
      # Store apps (Camera, Calculator) live behind a frame window that sometimes ignores WM_CLOSE.
      # Only these throwaway apps are ended by force; anything else is left to ask about unsaved work.
      $t = $w.title.ToLower(); $kill = if ($t -match 'camera') { 'WindowsCamera' } elseif ($t -match 'calculator') { 'CalculatorApp' } else { $null }
      if ($kill) {
        Get-Process -Name $kill -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 400
        $gone = -not [NeoWin]::IsWindow($w.h) -or -not [NeoWin]::IsWindowVisible($w.h); $how = 'ended the app'
      }
    }
    return @{ done = $gone; title = $w.title; app = $w.app; how = $how }
  }
  $was = Win-State $w.h
  $ok = switch ($a) {
    'focus' { [void](Raise $w); $true }
    'minimize' { $script:lastMin = $w.h; Set-Win-State $w.h 'minimized' }
    'maximize' { $z = Set-Win-State $w.h 'maximized'; if ($z) { try { [void](Raise $w) } catch { } }; $z }
    'restore' { $z = if ($was -eq 'minimized') { Set-Win-State $w.h 'shown' } else { Set-Win-State $w.h 'normal' }; if ($z) { try { [void](Raise $w) } catch { } }; $z }
    default { throw "unknown window action $a" }
  }
  if (-not $ok) { throw ("'" + $w.title + "' didn't " + $a + "; that window may have a fixed size or be running as administrator") }
  $now = Win-State $w.h
  @{ done = $true; title = $w.title; app = $w.app; state = $now; already = ($a -ne 'focus' -and $was -eq $now) }
}


# ---------------------------------------------------------------- input control
$vkNames = @{ enter = 0x0D; return = 0x0D; tab = 0x09; esc = 0x1B; escape = 0x1B; space = 0x20; backspace = 0x08; delete = 0x2E; del = 0x2E; insert = 0x2D
  up = 0x26; down = 0x28; left = 0x25; right = 0x27; home = 0x24; end = 0x23; pageup = 0x21; pagedown = 0x22
  ctrl = 0x11; control = 0x11; shift = 0x10; alt = 0x12; win = 0x5B; windows = 0x5B }
$extended = @(0x26, 0x28, 0x25, 0x27, 0x24, 0x23, 0x21, 0x22, 0x2E, 0x2D, 0x5B)
function Resolve-Vk([string]$name) {
  $n = $name.Trim().ToLower()
  if ($vkNames.ContainsKey($n)) { return [int]$vkNames[$n] }
  if ($n -match '^f([1-9]|1[0-2])$') { return 0x6F + [int]$Matches[1] }
  if ($n.Length -eq 1 -and $n -match '[a-z]') { return [int][char]$n.ToUpper() }
  if ($n.Length -eq 1 -and $n -match '[0-9]') { return [int][char]$n }
  throw "I don't know the key '$name'"
}
# Shortcuts that could run arbitrary things or end apps without asking are not Neo's to press.
$blockedCombos = @('alt+f4', 'win+r', 'win+x', 'ctrl+alt+delete', 'ctrl+alt+del', 'ctrl+shift+esc', 'win+l')

function Is-Password-Focus {
  try { $f = [Windows.Automation.AutomationElement]::FocusedElement; return ($null -ne $f -and $f.Current.IsPassword) } catch { return $false }
}
# Typing while a button, menu or tab has the focus would press it (Enter opens menus, Space
# presses buttons), so refuse unless the selected control takes text.
$noTyping = @('Button', 'MenuItem', 'Menu', 'MenuBar', 'TabItem', 'CheckBox', 'RadioButton', 'Hyperlink', 'ListItem', 'TreeItem',
  'SplitButton', 'ScrollBar', 'Slider', 'ToolBar', 'TitleBar', 'Header', 'HeaderItem', 'Thumb', 'DataItem')
function Check-Typing-Target {
  try {
    $f = [Windows.Automation.AutomationElement]::FocusedElement
    if ($null -eq $f) { return }
    $t = $f.Current.ControlType.ProgrammaticName.Replace('ControlType.', '')
    if ($noTyping -contains $t) { throw ("the selected control is a " + $t.ToLower() + " ('" + $f.Current.Name + "'), not a text box. Click into a text box first (ui.click with action focus)") }
  } catch [System.Management.Automation.RuntimeException] { throw } catch { }
}
function Bring-To-Front($target) {
  if (-not $target) { return $null }
  $w = Find-Window $target
  if ($null -eq $w) { throw ("no open window matches '" + $target + "'") }
  Raise $w
}
# The window the user means when they name none: the one in front, or, when that is Neo itself or
# the bare desktop, the one they were using just before it.
# $soft: pressing a button through its own interface works in the background, so not being able to
# bring the window forward is no reason to give up.
function Front-Window([bool]$soft = $false) {
  $w = Win-Info ([NeoInput]::GetForegroundWindow())
  if (-not ($skip -contains $w.pid) -and $w.title -and $w.title -ne 'Program Manager' -and -not (Is-Neo-Console $w)) { return $w }
  $b = User-Windows $false | Select-Object -First 1
  if ($null -eq $b) { throw "there's no app window open to act on" }
  if ($soft) { try { [void](Raise $b) } catch { }; return $b }
  Raise $b
}
function Raise($w) {
  for ($try = 0; $try -lt 3; $try++) {
    [void][NeoWin]::Focus($w.h); Start-Sleep -Milliseconds 300
    if ([NeoInput]::GetForegroundWindow() -eq $w.h) { break }
    if ($try -eq 1) { [NeoWin]::Bounce($w.h); Start-Sleep -Milliseconds 400; if ([NeoInput]::GetForegroundWindow() -eq $w.h) { break } }
  }
  if ([NeoInput]::GetForegroundWindow() -ne $w.h) {
    $o = ''; try { $o = (Win-Info ([NeoInput]::GetForegroundWindow())).app } catch { }
    throw ("couldn't bring '" + $w.title + "' to the front (Windows blocked it" + $(if ($o) { '; ' + $o + ' is holding the front' } else { '' }) + ')')
  }
  if ($browsers -contains $w.app) { [NeoWin]::Nudge($w.h) }
  $w
}
function Check-Foreground-Safe {
  $w = Front-Window
  if (Is-Password-Focus) { throw 'a password field is selected: I never type into those' }
  [NeoInput]::Hold = $w.h
  $w
}

$browsers = @('chrome', 'msedge', 'firefox', 'brave', 'opera', 'vivaldi')
# Is the cursor somewhere text can be edited? Erasing anywhere else could delete files or press things.
function Is-Editable($f, $front) {
  $app = $front.app
  if ([NeoWin]::IsTerminal($front.h)) { return $true }
  if ($null -eq $f) { return $false }
  try {
    if ($f.Current.IsPassword) { return $false }
    $t = $f.Current.ControlType.ProgrammaticName.Replace('ControlType.', ''); $p = $null
    if ($f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { return (-not $p.Current.IsReadOnly -and $t -in @('Edit', 'ComboBox', 'Document', 'Group', 'Custom', 'Pane')) }
    if ($t -eq 'Edit') { return $true }
    if ($t -eq 'Document' -and -not ($browsers -contains $app)) { return $f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p) }
  } catch { }
  $false
}
function Focused { try { [Windows.Automation.AutomationElement]::FocusedElement } catch { $null } }
# "type cats" with the cursor nowhere useful: use the window's search box, or its only text box.
# Returns the name of the box it moved to, or $null when the cursor was already in one.
function Enter-Text-Box($front) {
  $f = Focused
  if (Is-Editable $f $front) { return $null }
  $root = [Windows.Automation.AutomationElement]::FromHandle($front.h)
  $boxes = @((Ui-Elements $root 900) | Where-Object { $_.type -in @('Edit', 'ComboBox') })
  $page = @($boxes | Where-Object { $_.name -notmatch '(?i)address and search bar|^address' })
  $pick = $page | Where-Object { ($_.name + ' ' + $_.id) -match '(?i)search|find' } | Select-Object -First 1
  if (-not $pick -and $page.Count -eq 1) { $pick = $page[0] }
  if (-not $pick -and $browsers -contains $front.app) { $pick = $boxes | Select-Object -First 1 }
  if ($pick) {
    try { $pick.el.SetFocus(); Start-Sleep -Milliseconds 250 } catch { }
    if (Is-Editable (Focused) $front) { return ('' + $pick.name) }
    try { $b = $pick.rect; [NeoInput]::Click([int]($b.X + $b.Width / 2), [int]($b.Y + $b.Height / 2)); Start-Sleep -Milliseconds 300 } catch { }
    if (Is-Editable (Focused) $front) { return ('' + $pick.name) }
  }
  Check-Typing-Target  # says which control is in the way, if one is
  $null
}

# ---------------------------------------------------------------- exact edits
# Rust works out which characters are meant; this part reads the box, selects exactly those
# characters, checks the selection, and only then changes it.
$script:edits = New-Object Collections.ArrayList; $script:editId = 0
$uiaEnd = [Windows.Automation.Text.TextPatternRangeEndpoint]
$chatApps = @('WhatsApp', 'WhatsApp.Root', 'ms-teams', 'Teams', 'slack', 'Discord', 'Telegram', 'Signal')
function Text-Pattern($f) { $p = $null; if ($f -and $f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { $p } else { $null } }
function Edit-Text($f) {
  $p = Text-Pattern $f; if ($p) { return [string]$p.DocumentRange.GetText(-1) }
  $v = $null; if ($f -and $f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$v)) { return [string]$v.Current.Value }
  $null
}
function Remember-Edit($h, $before, $after, [string]$typed) {
  if ($null -eq $before -or $null -eq $after -or $before -ceq $after) { return $null }
  $script:editId++; [void]$script:edits.Add(@{ id = $script:editId; h = $h; before = $before; after = $after; typed = $typed })
  while ($script:edits.Count -gt 10) { $script:edits.RemoveAt(0) }
  $script:editId
}
# New lines: Enter would send the message in a chat box, so browsers and chat apps get Shift+Enter.
function Type-Text([string]$t) {
  $a = ''; try { $a = (Win-Info ([NeoInput]::GetForegroundWindow())).app } catch { }
  $soft = $t.Contains("`n") -and (($browsers -contains $a) -or ($chatApps -contains $a))
  if (-not $soft) { [NeoInput]::Text($t, $a -eq 'Notepad'); return }
  $first = $true
  foreach ($l in ($t -replace "`r", '') -split "`n") { if (-not $first) { Press 0x0D 1 @(0x10); Start-Sleep -Milliseconds 30 }; $first = $false; if ($l) { [NeoInput]::Text($l) } }
}
function Edit-Box {
  $front = Check-Foreground-Safe
  if ([NeoWin]::IsTerminal($front.h)) { throw "that's a terminal, so I can only type there, or erase the last word or the line" }
  $f = Focused
  if (-not (Is-Editable $f $front)) { throw ("the cursor isn't in a text box in " + $front.title + ". Click into the text first") }
  @{ front = $front; f = $f; tp = (Text-Pattern $f) }
}
# The start of the document up to character $at. Units and characters differ (a line break can be
# one or two), so move, measure and correct.
function Text-Up-To($doc, [int]$at) {
  $r = $doc.Clone(); $r.MoveEndpointByRange($uiaEnd::End, $doc, $uiaEnd::Start); $m = $at
  for ($i = 0; $i -lt 25; $i++) {
    if ($m -ne 0) { [void]$r.MoveEndpointByUnit($uiaEnd::End, [Windows.Automation.Text.TextUnit]::Character, $m) }
    $m = $at - $r.GetText(-1).Length
    if ($m -eq 0) { return $r }
  }
  throw "I couldn't reach that place in the text"
}
function Select-Exactly($box, [int]$a, [int]$b, [string]$expect) {
  $doc = $box.tp.DocumentRange
  $r = Text-Up-To $doc $b
  if ($a -eq $b) { $r.MoveEndpointByRange($uiaEnd::Start, $r, $uiaEnd::End) } else { $r.MoveEndpointByRange($uiaEnd::Start, (Text-Up-To $doc $a), $uiaEnd::End) }
  if ($r.GetText(-1) -cne $expect) { throw "the text isn't what I read a moment ago, so I left it alone" }
  $r.Select()
  for ($i = 0; $i -lt 12; $i++) {
    Start-Sleep -Milliseconds 25; $s = @($box.tp.GetSelection())
    if ($s.Count -and $s[0].GetText(-1) -ceq $expect) { return }
  }
  if ($a -ne $b) { throw "I couldn't select that text, so I left it alone" }
}
function Press-Combo([string]$combo) { foreach ($c in $combo -split ' ') { $k = @($c -split '\+' | ForEach-Object { if ($_ -eq 'period') { 0xBE } elseif ($_ -eq 'comma') { 0xBC } else { Resolve-Vk $_ } }); Press $k[-1] 1 @($k | Select-Object -SkipLast 1) ; Start-Sleep -Milliseconds 60 } }
$formatKeys = @{
  word = @{ bold = 'ctrl+b'; italic = 'ctrl+i'; underline = 'ctrl+u'; bigger = 'ctrl+shift+period'; smaller = 'ctrl+shift+comma'; center = 'ctrl+e'; left = 'ctrl+l'; right = 'ctrl+r'; justify = 'ctrl+j'; bullets = 'ctrl+shift+l'; heading = 'ctrl+alt+1' }
  gdocs = @{ bold = 'ctrl+b'; italic = 'ctrl+i'; underline = 'ctrl+u'; bigger = 'ctrl+shift+period'; smaller = 'ctrl+shift+comma'; center = 'ctrl+shift+e'; left = 'ctrl+shift+l'; right = 'ctrl+shift+r'; justify = 'ctrl+shift+j'; bullets = 'ctrl+shift+8'; heading = 'ctrl+alt+1' }
  wordpad = @{ bold = 'ctrl+b'; italic = 'ctrl+i'; underline = 'ctrl+u'; bigger = 'ctrl+shift+period'; smaller = 'ctrl+shift+comma'; center = 'ctrl+e'; left = 'ctrl+l'; right = 'ctrl+r'; justify = 'ctrl+j'; bullets = 'ctrl+shift+l' }
  basic = @{ bold = 'ctrl+b'; italic = 'ctrl+i'; underline = 'ctrl+u' }
}
function Format-Keys($front, [string]$how) {
  $set = if ($front.app -in @('WINWORD', 'OUTLOOK')) { 'word' } elseif ($front.app -eq 'wordpad') { 'wordpad' } elseif ($front.app -eq 'Notepad') { 'basic' }
    elseif ($browsers -contains $front.app) { if ($front.title -match 'Google Docs|Google Slides') { 'gdocs' } elseif ($front.title -match 'Gmail|Outlook|Notion|OneNote|Word') { 'basic' } else { '' } }
    elseif ($front.app -in @('ONENOTE', 'olk', 'POWERPNT', 'Notion')) { 'basic' } else { '' }
  if (-not $set) { throw ("the text box in " + $front.title + " has no formatting I know the keys for") }
  $k = $formatKeys[$set][$how]
  if (-not $k) { throw ("I don't know the keys for " + $how + " in " + $front.title) }
  $k
}
# How the selected text looks, as text to compare; $null when the app doesn't say.
function Look($tp, [string]$how) {
  $at = @{ bold = [Windows.Automation.TextPattern]::FontWeightAttribute; italic = [Windows.Automation.TextPattern]::IsItalicAttribute; underline = [Windows.Automation.TextPattern]::UnderlineStyleAttribute
    bigger = [Windows.Automation.TextPattern]::FontSizeAttribute; smaller = [Windows.Automation.TextPattern]::FontSizeAttribute }[$how]
  if (-not $tp -or -not $at) { return $null }
  try { $s = @($tp.GetSelection()); $v = $s[0].GetAttributeValue($at); if ($v -eq [Windows.Automation.AutomationElement]::NotSupported) { return $null }; return ('' + $v) } catch { return $null }
}
# The text box called $name in this window.
function Focus-Named-Box($front, [string]$name) {
  $root = [Windows.Automation.AutomationElement]::FromHandle($front.h); $isWeb = $browsers -contains $front.app
  $boxes = @((Page-Elements $root 1500 $front.app) | Where-Object { $_.type -in @('Edit', 'ComboBox') -or ($_.type -eq 'Document' -and -not $isWeb) })
  $hit = Best-Control $boxes @($name.Trim().ToLower()) $name.Trim().ToLower()
  if (-not $hit) {
    $names = @($boxes | ForEach-Object { $_.name } | Where-Object { $_ } | Select-Object -First 5) -join ', '
    throw ("I can't find a box called '" + $name + "' in " + $front.title + $(if ($names) { '. I can see: ' + $names } else { '' }))
  }
  try { $hit.el.SetFocus(); Start-Sleep -Milliseconds 200 } catch { }
  $same = { $f = Focused; $f -and ($f -eq $hit.el -or $f.Current.Name -eq $hit.el.Current.Name) -and (Is-Editable $f $front) }
  if (-not (& $same)) { $b = $hit.rect; [NeoInput]::Click([int]($b.X + $b.Width / 2), [int]($b.Y + $b.Height / 2)); Start-Sleep -Milliseconds 300 }
  if (-not (& $same)) { throw ("I found '" + $hit.name + "', but couldn't put the cursor in it") }
  $hit.name
}
# Ctrl+F, then wait for the search box to open: typing too early would land in the document.
function Do-Find($req) {
  if ($req.target) { [void](Bring-To-Front $req.target) }
  $front = Check-Foreground-Safe
  if ([NeoWin]::IsTerminal($front.h)) { throw "I can't search inside a terminal" }
  $key = { try { $f = Focused; (@($f.GetRuntimeId()) -join '.') } catch { '' } }
  $was = & $key; $wasBox = Is-Editable (Focused) $front; Press-Combo 'ctrl+f'; $sw = [Diagnostics.Stopwatch]::StartNew(); $ok = $false
  while (-not $ok -and $sw.ElapsedMilliseconds -lt 2500) { Start-Sleep -Milliseconds 100; $now = & $key; $ok = $now -and $now -ne $was -and (Is-Editable (Focused) $front) }
  if (-not $ok) { throw ($front.title + " didn't open a search box") }
  Press 0x41 1 @(0x11); Start-Sleep -Milliseconds 50; [NeoInput]::Text([string]$req.text); Start-Sleep -Milliseconds 250
  if ((Landed ([string]$req.text) (Focused-Text)) -eq $false) { throw 'the search box opened, but the words did not arrive' }
  Press 0x0D
  @{ searched = $true }
}
function Do-SaveAs($req) {
  $front = Check-Foreground-Safe
  $keys = if ($front.app -in @('WINWORD', 'EXCEL', 'POWERPNT', 'mspaint')) { 'f12' } elseif ($browsers -contains $front.app) { 'ctrl+s' } else { 'ctrl+shift+s' }
  $dlg = [NeoWin]::GetLastActivePopup($front.h)
  if ($dlg -eq $front.h) { Press-Combo $keys }  # else it is already open
  [NeoInput]::Hold = [IntPtr]::Zero
  $sw = [Diagnostics.Stopwatch]::StartNew(); $edit = $null
  while (-not $edit -and $sw.ElapsedMilliseconds -lt 7000) {
    Start-Sleep -Milliseconds 200
    try {
      $dlg = [NeoWin]::GetLastActivePopup($front.h); if ($dlg -eq $front.h) { $dlg = [NeoInput]::GetForegroundWindow() }
      $root = [Windows.Automation.AutomationElement]::FromHandle($dlg); if ($root.Current.ClassName -ne '#32770') { continue }
      $c = New-Object Windows.Automation.AndCondition((New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, '1001')), (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Edit)))
      $edit = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $c)
    } catch { }
  }
  if (-not $edit) { throw ($front.title + " didn't open a Save as window") }
  $p = $edit.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern); $edit.SetFocus(); Start-Sleep -Milliseconds 200
  # Typed, not set: the window keeps its own name for the file unless it sees keys.
  [NeoInput]::Hold = $dlg
  Press 0x41 1 @(0x11); Start-Sleep -Milliseconds 60; [NeoInput]::Text([string]$req.path)
  for ($i = 0; $i -lt 20 -and $p.Current.Value -ne [string]$req.path; $i++) { Start-Sleep -Milliseconds 100 }
  if ($p.Current.Value -ne [string]$req.path) { throw "I couldn't fill in the file name" }
  if ([NeoInput]::GetForegroundWindow() -ne $dlg) { throw 'the Save window is ready, but another window came to the front, so I did not press Save' }
  Press 0x0D
  $sw.Restart()
  while ([NeoWin]::IsWindow($dlg) -and $sw.ElapsedMilliseconds -lt 6000) {
    Start-Sleep -Milliseconds 150
    # Another question on top ("replace it?"): never answer yes. Cancel it and the saving.
    $q = [NeoWin]::GetLastActivePopup($dlg)
    if ($q -ne $dlg -and [NeoWin]::IsWindow($q)) {
      $what = (Win-Info $q).title
      # A Yes/No question ignores being closed: press its No (7), in the new and the old kind of dialog.
      [void][NeoWin]::PostMessage($q, 0x466, [IntPtr]7, [IntPtr]::Zero); Start-Sleep -Milliseconds 300
      if ([NeoWin]::IsWindow($q)) { [void][NeoWin]::PostMessage($q, 0x111, [IntPtr]7, [IntPtr]::Zero); Start-Sleep -Milliseconds 300 }
      foreach ($x in @($q, $dlg | Where-Object { [NeoWin]::IsWindow($_) })) { try { [Windows.Automation.AutomationElement]::FromHandle($x).GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() } catch { }; Start-Sleep -Milliseconds 400 }
      throw ("Windows asked something before saving ('" + $what + "'), so I cancelled. Nothing was saved")
    }
  }
  if ([NeoWin]::IsWindow($dlg)) { throw 'the Save window is still open and may be asking you something' }
  $dir = [IO.Path]::GetDirectoryName([string]$req.path); $name = [IO.Path]::GetFileName([string]$req.path); $sw.Restart(); $hit = $null
  while (-not $hit -and $sw.ElapsedMilliseconds -lt 4000) { $hit = Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -eq $name -or $_.BaseName -eq $name } | Select-Object -First 1; if (-not $hit) { Start-Sleep -Milliseconds 200 } }
  if (-not $hit) { throw "the Save window closed, but I can't find the file" }
  @{ saved = $hit.FullName }
}
function Do-EditUndo($req) {
  $e = $script:edits | Where-Object { $_.id -eq [int]$req.edit } | Select-Object -First 1
  if (-not $e) { throw "I no longer remember that change. Say 'undo typing' to press Ctrl+Z" }
  if (-not [NeoWin]::IsWindow($e.h)) { throw 'that window is closed' }
  if ([NeoInput]::GetForegroundWindow() -ne $e.h) { [void](Raise (Win-Info $e.h)) }
  $box = Edit-Box; $now = Edit-Text $box.f
  if ($now -cne $e.after) { throw "the text has changed since then, so I left it alone. Say 'undo typing' to press Ctrl+Z" }
  $seen = 0
  for ($i = 0; $i -lt 80 -and $now -cne $e.before; $i++) {
    $was = $now; Press 0x5A 1 @(0x11); Start-Sleep -Milliseconds 110; $now = Edit-Text $box.f
    if ($was -ceq $now) { $seen++; if ($seen -ge 3) { break } } else { $seen = 0; if ($now -ceq $e.after) { break } }  # simple boxes undo only once, then redo
  }
  if ($now -cne $e.before) {  # the app joined it with an earlier change: put the text back directly
    $v = $null
    if ($e.before.Length -lt 9000 -and $box.f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$v) -and -not $v.Current.IsReadOnly) { $v.SetValue($e.before); Start-Sleep -Milliseconds 150; $now = Edit-Text $box.f }
    if ((Squash $now) -cne (Squash $e.before) -and $now -ceq $e.after -and $e.before.Length -lt 20000) {
      Press 0x24 1 @(0x11); Press 0x23 1 @(0x11, 0x10); Start-Sleep -Milliseconds 80
      if ($e.before) { Type-Text ($e.before -replace "`r`n?", "`n") } else { Press 0x08 }
      for ($i = 0; $i -lt 30 -and (Squash $now) -cne (Squash $e.before); $i++) { Start-Sleep -Milliseconds 100; $now = Edit-Text $box.f }
    }
    if ((Squash $now) -cne (Squash $e.before)) { throw 'the app undid something different; check the text' }
  }
  [void]$script:edits.Remove($e); $script:lastTyped = $null
  @{ undone = $true }
}
function Do-Edit($req) {
  if ($req.op -eq 'undo') { return Do-EditUndo $req }
  if ($req.op -eq 'save_as') { return Do-SaveAs $req }
  if ($req.op -eq 'find') { return Do-Find $req }
  if ($req.target) { [void](Bring-To-Front $req.target) }
  $box = Edit-Box; $f = $box.f; $h = $box.front.h
  $t = Edit-Text $f
  if ($null -eq $t) { throw ("I can't read the text in " + $box.front.title + ", so I can't edit parts of it") }
  if ($t.Length -gt 300000) { throw 'that document is too long for me to edit by parts' }
  if ($req.op -eq 'state') {
    $a = $t.Length; $b = $a
    if ($box.tp) {
      $s = @($box.tp.GetSelection())
      if ($s.Count) {
        $r = $box.tp.DocumentRange.Clone(); $r.MoveEndpointByRange($uiaEnd::End, $s[0], $uiaEnd::Start); $a = $r.GetText(-1).Length
        $b = $a + $s[0].GetText(-1).Length
      }
    }
    $last = $script:edits | Where-Object { $_.h -eq $h -and $_.after -ceq $t } | Select-Object -Last 1
    return @{ text = $t; length = $t.Length; start = $a; end = $b; typed = $(if ($last) { $last.typed } else { '' }); window = $box.front.title; app = $box.front.app; hwnd = [long]$h }
  }
  if ([long]$h -ne [long]$req.window -or $t.Length -ne [int]$req.length) { throw 'the window or its text changed meanwhile, so I left it alone' }
  $list = @($req.edits | Where-Object { $_ })
  if ($req.act -eq 'format') { $keys = Format-Keys $box.front ([string]$req.format) }
  if (-not $box.tp) {  # no selecting here: only whole-value changes
    $v = $null
    if ($req.act -ne 'write' -or $t.Length -ge 9000 -or -not $f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$v)) { throw ("I can't select text in " + $box.front.title) }
    $v.SetValue([string]$req.want)
  } else {
    foreach ($e in $list) {
      Select-Exactly $box ([int]$e.range[0]) ([int]$e.range[1]) ([string]$e.expect)
      if ($req.act -eq 'write') {
        if ([string]$e.with) { Type-Text ([string]$e.with) } elseif ([string]$e.expect) { Press 0x08 }
        if ($list.Count -gt 1) { Start-Sleep -Milliseconds 40 }
      }
    }
  }
  switch ($req.act) {
    'select' { return @{ selected = $true } }
    'format' { $was = Look $box.tp $req.format; Press-Combo $keys; $looks = $null; for ($i = 0; $i -lt 8 -and $looks -ne $true; $i++) { Start-Sleep -Milliseconds 80; $is = Look $box.tp $req.format; $looks = if ($null -eq $is) { $null } else { $is -cne $was } }; if ($looks -eq $false -and $list.Count) { throw ('I pressed the keys for ' + $req.format + ', but the text looks the same') }; return @{ formatted = $true; looks = ($looks -eq $true) } }
    'copy' { $n = [NeoInput]::GetClipboardSequenceNumber(); Press 0x43 1 @(0x11); for ($i = 0; $i -lt 20 -and [NeoInput]::GetClipboardSequenceNumber() -eq $n; $i++) { Start-Sleep -Milliseconds 50 }
      if ([NeoInput]::GetClipboardSequenceNumber() -eq $n) { throw "I selected it, but the app didn't copy it" }; return @{ copied = $true } }
    'cut' { Press 0x58 1 @(0x11) }
    'paste' { Press 0x56 1 @(0x11) }
  }
  $goal = if ($req.act -eq 'write') { Squash ([string]$req.want) } else { $null }
  $sw = [Diagnostics.Stopwatch]::StartNew(); $still = 0; $now = $t
  while ($sw.ElapsedMilliseconds -lt 10000) {
    Start-Sleep -Milliseconds 60; $was = $now; $now = Edit-Text $f
    if ($null -ne $goal -and $now -cne $t -and (Squash $now) -ceq $goal) { break }
    if ($was -ceq $now) { $still += 60 } else { $still = 0 }
    if ($still -gt $(if ($now -ceq $t) { 2500 } else { 700 })) { break }  # autocorrect may have changed it a little
  }
  if ($now -ceq $t) { throw 'I pressed the keys, but the text did not change' }
  $script:lastTyped = $null
  # Back to where the user was dictating.
  if ($null -ne $req.caret -and $box.tp -and $now -ceq ([string]$req.want)) { try { $r = Text-Up-To $box.tp.DocumentRange ([int]$req.caret); $r.MoveEndpointByRange($uiaEnd::Start, $r, $uiaEnd::End); $r.Select() } catch { } }
  @{ changed = $true; exact = ($null -eq $goal -or (Squash $now) -ceq $goal); edit = (Remember-Edit $h $t $now $(if ($list.Count -eq 1 -and $list[0].with) { [string]$list[0].with } else { '' })) }
}

# ---------------------------------------------------------------- erasing text
$script:lastTyped = $null
function Press([int]$vk, [int]$times = 1, [int[]]$with = @()) {
  [NeoInput]::StillThere()
  foreach ($m in $with) { [NeoInput]::Vk([uint16]$m, $false, $false) }
  try { for ($i = 0; $i -lt $times; $i++) { $x = ($extended -contains $vk); [NeoInput]::Vk([uint16]$vk, $false, $x); [NeoInput]::Vk([uint16]$vk, $true, $x); if ($i % 10 -eq 9) { Start-Sleep -Milliseconds 15; [NeoInput]::StillThere() } } }
  finally { foreach ($m in $with) { [NeoInput]::Vk([uint16]$m, $true, $false) } }
}
# Select the last place $text appears in the focused box. $true when it is now selected.
function Select-Text($f, [string]$text) {
  $p = $null
  if ($f -and $f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) {
    $hit = $p.DocumentRange.FindText($text, $true, $true)
    if ($hit) { $hit.Select(); Start-Sleep -Milliseconds 120; return $true }
  }
  $false
}
function Do-Erase($req) {
  [void](Bring-To-Front $req.target)
  $front = Check-Foreground-Safe
  $term = [NeoWin]::IsTerminal($front.h); $f = Focused
  if (-not (Is-Editable $f $front)) { throw ("the cursor isn't in a text box in " + $front.title + ", so I didn't erase anything. Click into the text first") }
  $before = if ($term) { $null } else { Focused-Text }
  $exact = if ($term) { $null } else { Edit-Text $f }
  $n = if ($req.count) { [Math]::Max(1, [Math]::Min(200, [int]$req.count)) } else { 1 }
  $what = [string]$req.what; $text = [string]$req.text; $note = $null
  if ($what -eq 'typed') {  # "erase that": what is selected, else what Neo typed last
    $sel = ''; $p = $null
    try { if (-not $term -and $f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { $sel = -join ($p.GetSelection() | ForEach-Object { $_.GetText(5000) }) } } catch { }
    $lt = $script:lastTyped
    if ($sel) { Press 0x08 }
    elseif ($lt -and $lt.h -eq $front.h -and ($term -or ($before -and $before.TrimEnd().EndsWith($lt.text.TrimEnd())))) { if ($term) { Press 0x1B } else { Press 0x08 $lt.text.Length } }
    elseif ($term) { Press 0x1B }
    elseif ($lt -and $lt.h -eq $front.h -and $before -and $before.IndexOf($lt.text) -ge 0 -and $before.IndexOf($lt.text) -eq $before.LastIndexOf($lt.text) -and (Select-Text $f $lt.text)) { Press 0x08 }
    else { throw "I'm not sure which text you mean. Say 'erase the last word', 'erase the line', 'erase everything', or 'erase the word ...'" }
    $script:lastTyped = $null
  } else {
    switch ($what) {
      'character' { Press 0x08 $n }
      # Plain Windows text boxes turn Ctrl+Backspace into a stray character: select, then delete.
      'word' { if ($term) { Press 0x08 $n @(0x11) } else { Press 0x25 $n @(0x11, 0x10); Start-Sleep -Milliseconds 60; Press 0x08 } }
      'line' { if ($term) { Press 0x1B } else { Press 0x23; Press 0x24 1 @(0x10); Press 0x08 } }
      'all' { if ($term) { Press 0x1B } else {  # start to end, because some older text boxes ignore Ctrl+A
        Press 0x24 1 @(0x11); Press 0x23 1 @(0x11, 0x10); Start-Sleep -Milliseconds 80; Press 0x08; Start-Sleep -Milliseconds 150
        if (('' + (Focused-Text)).Trim()) { Press 0x41 1 @(0x11); Start-Sleep -Milliseconds 80; Press 0x08 } } }
      'text' {
        if (-not $text.Trim()) { throw 'which words should I erase?' }
        if ($term) { throw "I can't pick out a word inside a terminal. Say 'erase the last word' or 'erase the line'" }
        $with = [string]$req.with
        if (Select-Text $f $text) { if ($with) { [NeoInput]::Text($with) } else { Press 0x08 } }
        else {
          $p = $null; $cur = $null
          if ($f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $cur = [string]$p.Current.Value }
          $i = if ($cur) { $cur.ToLower().LastIndexOf($text.ToLower()) } else { -1 }
          # Writing back a value the app cut short would delete the rest of the document.
          if ($cur -and $cur.Length -ge 9000) { throw ("I can't find '" + $text + "' in that text box, so I left it alone") }
          if ($i -lt 0) { throw ("I can't find '" + $text + "' in that text box") }
          $p.SetValue($cur.Substring(0, $i) + $with + $cur.Substring($i + $text.Length))
        }
      }
      default { throw 'what must be typed, character, word, line, all or text' }
    }
    $script:lastTyped = $null
  }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $after = $before; $total = [Diagnostics.Stopwatch]::StartNew()  # $sw counts the time without a change
  do {
    $was = $after; Start-Sleep -Milliseconds 250; $after = if ($term) { $null } else { Focused-Text }
    if ($was -cne $after) { $sw.Restart() }
  } while ($null -ne $before -and $before.Trim() -and $null -ne $after -and ($before -ceq $after -or ($what -eq 'all' -and $after.Trim())) -and $sw.ElapsedMilliseconds -lt 3500 -and $total.ElapsedMilliseconds -lt 10000)
  if ($term -or $null -eq $before -or $null -eq $after) { $state = 'unknown' }
  elseif ($before -ceq $after) { if ($before.Trim()) { throw 'I pressed the keys, but the text did not change' } else { $state = 'empty' } }
  elseif ($what -eq 'all' -and $after.Trim()) { throw 'I could only erase part of the text' }
  else { $state = 'yes' }
  @{ erased = $what; edit = $(if ($state -eq 'yes') { Remember-Edit $front.h $exact (Edit-Text $f) '' }); window = $front.title; app = $front.app; verified = $(if ($term) { 'terminal' } else { $state }); left = $(if ($null -ne $after) { $after.Trim().Length } else { $null }) }
}

function Do-Input($req) {
  $w = Bring-To-Front $req.target
  $front = Check-Foreground-Safe
  switch ($req.action) {
    'type' {
      $box = if ($req.box) { Focus-Named-Box $front ([string]$req.box) } else { Enter-Text-Box $front }
      $t = [string]$req.text
      # In a terminal every line break would run what is there so far.
      if ([NeoWin]::IsTerminal($front.h)) { $t = ($t -replace '\s*\n\s*', ' ') }
      if ($req.box -and $req.replace -eq $true) {
        if ((Focused-Text) -ceq $t) { return @{ typed = $t.Length; into = $front.title; app = $front.app; verified = 'yes'; box = $box } }
        Press 0x24 1 @(0x11); Press 0x23 1 @(0x11, 0x10); Start-Sleep -Milliseconds 80
      }
      if ($t.Length -eq 0) { throw 'nothing to type' }
      if ($t.Length -gt 2000) { throw 'that is too much text to type at once (2000 characters max)' }
      if ($req.submit -eq $true -and [NeoWin]::IsTerminal($front.h) -and $t -match $dangerousShell) { throw "I won't run that in a shell (it looks destructive). I can type it without pressing Enter so you can check it first" }
      $v = Type-Verified $t $front.title
      $script:lastTyped = @{ text = $t; h = $front.h }
      if ($req.submit -eq $true) { [NeoInput]::Vk(0x0D, $false, $false); [NeoInput]::Vk(0x0D, $true, $false); $script:lastTyped = $null; $script:lastEdit = $null; Start-Sleep -Milliseconds 500 }
      @{ typed = $t.Length; edit = $script:lastEdit; into = $front.title; app = $front.app; verified = $v; box = $box; submitted = ($req.submit -eq $true) }
    }
    'keys' {
      $combo = ([string]$req.keys).ToLower() -replace '\s*\+\s*', '+' -replace 'control', 'ctrl' -replace 'windows', 'win'
      $norm = ($combo -replace '\s', '')
      if ($blockedCombos -contains $norm) { throw "I don't press $norm (use the dedicated command for that)" }
      foreach ($chord in ($combo -split '\s+')) {
        $parts = @($chord -split '\+' | Where-Object { $_ }); if ($parts.Count -eq 0) { continue }
        $vks = @($parts | ForEach-Object { Resolve-Vk $_ })
        foreach ($v in $vks) { [NeoInput]::Vk([uint16]$v, $false, ($extended -contains $v)) }
        for ($i = $vks.Count - 1; $i -ge 0; $i--) { [NeoInput]::Vk([uint16]$vks[$i], $true, ($extended -contains $vks[$i])) }
        Start-Sleep -Milliseconds 40
      }
      @{ pressed = $combo; into = $front.title; app = $front.app }
    }
    'scroll' {
      $r = New-Object NeoWin+RECT; [void][NeoWin]::GetWindowRect($front.h, [ref]$r)
      $amt = if ($req.amount) { [int]$req.amount } else { 3 }; $amt = [Math]::Max(1, [Math]::Min(30, $amt))
      $d = switch ($req.direction) { 'up' { 120 } 'down' { -120 } 'left' { -120 } 'right' { 120 } default { throw 'direction must be up, down, left or right' } }
      $horiz = $req.direction -in @('left', 'right')
      for ($i = 0; $i -lt $amt; $i++) { [NeoInput]::Wheel([int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2), $d, $horiz); Start-Sleep -Milliseconds 30 }
      @{ scrolled = $req.direction; amount = $amt; in = $front.title }
    }
    default { throw ('unknown input action ' + $req.action) }
  }
}

$uiTypes = @('Button', 'MenuItem', 'TabItem', 'CheckBox', 'RadioButton', 'Hyperlink', 'ListItem', 'Edit', 'ComboBox', 'SplitButton', 'TreeItem', 'DataItem', 'Document')
# Windows enlarges older apps itself, and the parts of their controls that aren't windows (tree rows,
# tabs, menu items) then report positions from before the enlargement: 16 pixels apart on screen rows
# of 20. Without this, a number label or a mouse click lands on a neighbouring row.
function Real-Rect($e, $r, [int]$own, $rid, [IntPtr]$win, [double]$k) {
  if ($r.IsEmpty -or $own -ne 0 -or $null -eq $rid -or $rid.Count -lt 2) { return $r }
  $h = [IntPtr][int]$rid[1]; if ($h -eq [IntPtr]::Zero -or $h -eq $win) { return $r }
  $b = New-Object NeoWin+RECT; if (-not [NeoWin]::GetWindowRect($h, [ref]$b)) { return $r }
  $ox = 0; $oy = 0  # menus and other drawn controls: measured from the corner of the screen
  if ([NeoWin]::ClassOf($h) -match 'SysTreeView32|SysTabControl32|SysListView32|LISTBOX|COMBOBOX|ToolbarWindow32|SysHeader32|statusbar') { $ox = $b.L; $oy = $b.T }
  $q = New-Object Windows.Rect ($ox + ($r.X - $ox) * $k), ($oy + ($r.Y - $oy) * $k), ($r.Width * $k), ($r.Height * $k)
  $cx = $q.X + $q.Width / 2; $cy = $q.Y + $q.Height / 2
  if ($cx -lt $b.L -or $cx -gt $b.R -or $cy -lt $b.T -or $cy -gt $b.B) { return $r }  # not where that control is
  $q
}
function Ui-Elements($root, [int]$max, [bool]$unnamed = $false, [bool]$offscreen = $false) {
  $AE = [Windows.Automation.AutomationElement]; $CT = [Windows.Automation.ControlType]
  $conds = @($uiTypes | ForEach-Object { New-Object Windows.Automation.PropertyCondition($AE::ControlTypeProperty, $CT::($_)) })
  $or = New-Object Windows.Automation.OrCondition($conds)
  # Fetch every property in one go: asking the app for each one separately takes seconds on a big page.
  $cr = New-Object Windows.Automation.CacheRequest
  foreach ($pr in @($AE::NameProperty, $AE::AutomationIdProperty, $AE::HelpTextProperty, $AE::ControlTypeProperty, $AE::IsOffscreenProperty, $AE::IsEnabledProperty, $AE::IsPasswordProperty, $AE::BoundingRectangleProperty, $AE::NativeWindowHandleProperty, $AE::RuntimeIdProperty)) { $cr.Add($pr) }
  $win = [IntPtr]$root.Current.NativeWindowHandle; $key = [string]$win; $k = [NeoWin]::Stretch($win)
  $ids = [int[]]@($uiTypes | ForEach-Object { $CT::($_).Id })
  $all = [NeoTree]::Find($root, $or, $ids, $cr, $offscreen, ($script:slowWin[$key] -gt [DateTime]::UtcNow), 2000)
  # Remembered for a minute only: the user may switch to a page without the big table.
  if ([NeoTree]::Slow -and -not ($script:slowWin[$key] -gt [DateTime]::UtcNow)) { $script:slowWin[$key] = [DateTime]::UtcNow.AddSeconds(60) }
  $out = New-Object System.Collections.ArrayList; $script:greyed = @{}
  foreach ($e in $all) {
    if ($out.Count -ge $max) { break }
    try {
      $c = $e.Cached
      if (-not $c.IsEnabled -and -not $c.IsOffscreen -and $c.Name) { $script:greyed[(Plain $c.Name)] = 1 }
      if ((-not $offscreen -and $c.IsOffscreen) -or -not $c.IsEnabled -or $c.IsPassword) { continue }
      $type = $c.ControlType.ProgrammaticName.Replace('ControlType.', '')
      $name = $c.Name; if (-not $name) { $name = $c.AutomationId }
      if (-not $name -and -not $unnamed -and $type -ne 'Edit') { continue }
      $rect = $c.BoundingRectangle
      if ($k -ne 1.0) { $rect = Real-Rect $e $rect $c.NativeWindowHandle $e.GetCachedPropertyValue($AE::RuntimeIdProperty) $win $k }
      [void]$out.Add(@{ name = $name; id = $c.AutomationId; help = $c.HelpText; type = $type; rect = $rect; off = $c.IsOffscreen; el = $e })
    } catch { }
  }
  ,$out
}
# A browser describes a page to other programs only once someone asks, and a page that has just opened
# may have nothing to show yet: ask again for a moment instead of saying a button isn't there.
function Page-Elements($root, [int]$max, [string]$app) {
  $sw = [Diagnostics.Stopwatch]::StartNew(); $script:pageEmpty = $false
  while ($true) {
    $els = Ui-Elements $root $max
    if ($browsers -notcontains $app) { break }
    if ($sw.ElapsedMilliseconds -gt 2500) { $script:pageEmpty = $true; break }
    $doc = $els | Where-Object { $_.type -eq 'Document' } | Sort-Object { -($_.rect.Width * $_.rect.Height) } | Select-Object -First 1
    if ($doc -and @($els | Where-Object { $_.type -ne 'Document' -and $doc.rect.Contains($_.rect) } | Select-Object -First 1).Count) { break }
    try { [NeoWin]::Nudge([IntPtr]$root.Current.NativeWindowHandle) } catch { }
    Start-Sleep -Milliseconds 300
  }
  ,$els
}
function Plain([string]$s) { (($s.ToLower() -replace "[^\p{L}\p{N}]+", ' ').Trim()) }
# What the user's word for the kind of control allows.
$kindTypes = @{ button = @('Button', 'SplitButton', 'MenuItem'); link = @('Hyperlink'); result = @('Hyperlink'); video = @('Hyperlink'); tab = @('TabItem'); checkbox = @('CheckBox')
  box = @('Edit', 'ComboBox'); field = @('Edit', 'ComboBox'); item = @('ListItem', 'DataItem', 'TreeItem', 'MenuItem'); option = @('ListItem', 'RadioButton', 'MenuItem', 'TreeItem', 'CheckBox'); menu = @('MenuItem') }
# The best match among all controls, not the first that happens to contain the word.
function Best-Control($els, $cands, [string]$want) {
  $hint = $null; $lastWord = ($want -split '\s+')[-1]; if ($kindTypes.ContainsKey($lastWord)) { $hint = $kindTypes[$lastWord] }
  $best = $null; $top = 44; $ci = 0
  foreach ($cand in $cands) {
    $c = Plain $cand; if (-not $c) { $ci++; continue }
    $cw = @($c -split ' '); $idc = $c -replace ' ', ''
    foreach ($e in $els) {
      $n = Plain $e.name; $sc = 0
      if ($n -eq $c) { $sc = 100 }
      elseif ($e.id -and (($e.id.ToLower() -replace 'button$', '') -eq $idc)) { $sc = 92 }
      elseif ($n.StartsWith($c + ' ')) { $sc = 80 }
      elseif ((' ' + $n + ' ').Contains(' ' + $c + ' ')) { $sc = 70 }
      elseif ($cw.Count -eq 1 -and $n -notmatch ' ' -and (Edit-Close $n $c)) { $sc = 62 }
      elseif ($cw.Count -gt 1 -and @($cw | Where-Object { -not (' ' + $n + ' ').Contains(' ' + $_ + ' ') }).Count -eq 0) { $sc = 60 }
      elseif ($e.help -and (' ' + (Plain $e.help) + ' ').Contains(' ' + $c + ' ')) { $sc = 55 }
      elseif ($c.Length -ge 4 -and $n.Contains($c)) { $sc = 50 }
      if ($sc -eq 0) { continue }
      $sc -= [Math]::Min(9, [Math]::Max(0, ($n.Length - $c.Length) / 8)) + 3 * [Math]::Min(6, $ci)
      if ($hint -and $hint -contains $e.type) { $sc += 12 }
      if ($e.type -eq 'Document') { $sc -= 25 }
      if ($e.type -in @('ListItem', 'DataItem')) { $sc -= 4 }  # the link or button inside the row wins
      if ($sc -gt $top) { $top = $sc; $best = $e }
    }
    $ci++
  }
  $best
}
# "the second video", "the third link": controls of that kind in reading order, each thing once.
function Kind-List($root, [string]$kind, [string]$app, [bool]$below = $false) {
  $els = if ($below) { Ui-Elements $root 3000 $false $true } else { Page-Elements $root 3000 $app }
  $isWeb = $browsers -contains $app
  $area = $null
  if ($isWeb) { $area = $els | Where-Object { $_.type -eq 'Document' } | Sort-Object { -($_.rect.Width * $_.rect.Height) } | Select-Object -First 1 }
  $types = $kindTypes[$kind]; if ($isWeb -and $kind -in @('item', 'option')) { $types = $types + 'Hyperlink' }
  # "The second button" never means the window's own minimize / maximize / close.
  $top = $root.Current.BoundingRectangle.Y + 60
  $seen = @{}; $list = New-Object System.Collections.ArrayList
  foreach ($e in $els) {
    if ($types -notcontains $e.type) { continue }
    if (-not $below -and ($e.rect.IsEmpty -or $e.rect.Width -lt 8 -or $e.rect.Height -lt 8)) { continue }
    if (-not $below -and $area -and $kind -notin @('tab', 'button') -and -not $area.rect.IntersectsWith($e.rect)) { continue }
    if ($e.rect.Y -lt $top -and $e.name -in @('Minimize', 'Minimise', 'Maximize', 'Maximise', 'Restore', 'Restore Down', 'Close', 'System')) { continue }
    $key = $e.name
    if ($kind -in @('link', 'result', 'video')) {
      $p = $null; $url = ''; try { if ($e.el.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $url = [string]$p.Current.Value } } catch { }
      if ($kind -eq 'video' -and $url -notmatch '/watch\?|/shorts/[\w-]+|/videos?/[\w-]+|youtu\.be/[\w-]+') { continue }
      if ($kind -eq 'result' -and ($url -match '^https?://([a-z]+\.)*(google|bing|duckduckgo)\.[a-z.]+/' -or ('' + $e.name).Length -lt 12)) { continue }
      $key = if ($url -match '[?&]v=([\w-]+)') { $Matches[1] } elseif ($url) { $url } else { $e.name }
    }
    if ($seen.ContainsKey($key)) { continue }; $seen[$key] = 1
    [void]$list.Add($e)
  }
  if ($below) { return @($list) }  # already in page order
  @($list | Sort-Object @{ Expression = { [int]($_.rect.Y / 30) } }, @{ Expression = { $_.rect.X } })
}

# ---------------------------------------------------------------- number labels over what can be clicked
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing @'
using System; using System.Drawing; using System.Threading; using System.Windows.Forms;
public class NeoLabels : Form {
  static NeoLabels cur; int[] xs, ys; System.Windows.Forms.Timer timer;
  protected override CreateParams CreateParams { get { var c = base.CreateParams; c.ExStyle |= 0x80 | 0x20 | 0x8 | 0x08000000; return c; } } // tool window, click-through, topmost, never focused
  protected override bool ShowWithoutActivation { get { return true; } }
  NeoLabels(Rectangle area, int[] x, int[] y, int secs) {
    xs = x; ys = y; FormBorderStyle = FormBorderStyle.None; ShowInTaskbar = false; StartPosition = FormStartPosition.Manual; Bounds = area; TopMost = true;
    AutoScaleMode = AutoScaleMode.None; BackColor = Color.Fuchsia; TransparencyKey = Color.Fuchsia; DoubleBuffered = true;
    timer = new System.Windows.Forms.Timer(); timer.Interval = secs * 1000; timer.Tick += delegate { Close(); }; timer.Start();
    FormClosed += delegate { timer.Stop(); if (cur == this) cur = null; };
  }
  protected override void OnPaint(PaintEventArgs e) {
    var g = e.Graphics; g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.SingleBitPerPixelGridFit;
    using (var f = new Font("Segoe UI", 15, FontStyle.Bold, GraphicsUnit.Pixel)) using (var bg = new SolidBrush(Color.FromArgb(255, 214, 64))) using (var pen = new Pen(Color.Black, 1))
      for (int i = 0; i < xs.Length; i++) {
        string s = (i + 1).ToString(); var sz = g.MeasureString(s, f);
        var r = new Rectangle(Math.Max(0, xs[i] - Left), Math.Max(0, ys[i] - Top), (int)sz.Width, (int)sz.Height - 2);
        g.FillRectangle(bg, r); g.DrawRectangle(pen, r); g.DrawString(s, f, Brushes.Black, r.X, r.Y - 1);
      }
  }
  public static bool Active { get { return cur != null; } }
  public static void ShowLabels(int l, int t, int w, int h, int[] x, int[] y, int secs) {
    HideLabels(); var ready = new ManualResetEvent(false);
    var th = new Thread(delegate() { var f = new NeoLabels(new Rectangle(l, t, w, h), x, y, secs); f.Shown += delegate { cur = f; ready.Set(); }; Application.Run(f); });
    th.SetApartmentState(ApartmentState.STA); th.IsBackground = true; th.Start(); ready.WaitOne(3000);
  }
  public static void HideLabels() { var f = cur; cur = null; if (f != null) try { f.Invoke(new MethodInvoker(f.Close)); } catch { } }
}
'@
$script:numbered = $null
function Do-Numbers($req) {
  if ($req.action -eq 'hide') { [NeoLabels]::HideLabels(); $script:numbered = $null; return @{ hidden = $true } }
  [NeoLabels]::HideLabels()
  $reg = Screen-Region $req; $w = $reg.win
  $box = New-Object Windows.Rect $reg.l, $reg.t, $reg.w, $reg.h
  $items = New-Object System.Collections.ArrayList
  foreach ($e in (Ui-Elements ([Windows.Automation.AutomationElement]::FromHandle($w.h)) 1500 $true)) {
    if ($items.Count -ge 150) { break }
    $q = $e.rect
    if ($e.type -eq 'Document' -or $q.IsEmpty -or $q.Width -lt 8 -or $q.Height -lt 8 -or -not $box.Contains((New-Object Windows.Point ($q.X + $q.Width / 2), ($q.Y + $q.Height / 2)))) { continue }
    $dup = $false; foreach ($o in $items) { if ([Math]::Abs($o.x - $q.X) -lt 14 -and [Math]::Abs($o.y - $q.Y) -lt 12) { $dup = $true; break } }
    if (-not $dup) { [void]$items.Add(@{ x = $q.X; y = $q.Y; cx = [int]($q.X + $q.Width / 2); cy = [int]($q.Y + $q.Height / 2); e = $e; name = $e.name }) }
  }
  if ($items.Count -lt 3) {  # an app that draws its own controls: number the text it shows
    $items.Clear()
    foreach ($ln in ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0) | Group-Object { $_.line })) {
      if ($items.Count -ge 150) { break }
      $a = $ln.Group[0]; $z = $ln.Group[-1]
      [void]$items.Add(@{ x = $a.x; y = $a.y; cx = [int](($a.x + $z.x + $z.w) / 2); cy = [int]($a.y + $a.h / 2); e = $null; name = (($ln.Group | ForEach-Object { $_.text }) -join ' ') })
    }
  }
  if ($items.Count -eq 0) { throw ("I can't see anything to click in " + $w.title) }
  $sorted = @($items | Sort-Object @{ Expression = { [int]($_.y / 20) } }, @{ Expression = { $_.x } })
  $script:numbered = @{ win = $w; items = $sorted }
  [NeoLabels]::ShowLabels($reg.l, $reg.t, $reg.w, $reg.h, [int[]]@($sorted | ForEach-Object { [int]$_.x }), [int[]]@($sorted | ForEach-Object { [int]$_.y }), 60)
  @{ window = $w.title; count = $sorted.Count }
}

# ---------------------------------------------------------------- find text on screen and click it
# Many apps (games, canvas apps, some Electron UIs) expose no named controls. Windows' own OCR reads
# the pixels and returns every word with its position, so Neo can still find "Apps" and click it.
function AwaitW($op, [Type]$ty) { $task = $asTask0.MakeGenericMethod($ty).Invoke($null, @($op)); if (-not $task.Wait(20000)) { throw 'screen reading timed out' }; $task.Result }
function Ocr-Words([int]$l, [int]$t, [int]$w, [int]$hgt, [double]$scale) {
  $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
  $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics, ContentType = WindowsRuntime]
  $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
  $src = New-Object Drawing.Bitmap $w, $hgt
  $g0 = [Drawing.Graphics]::FromImage($src); $g0.CopyFromScreen($l, $t, 0, 0, $src.Size); $g0.Dispose()
  if ($scale -ne 1.0) {  # small UI text reads far better when enlarged
    $big = New-Object Drawing.Bitmap ([int]($w * $scale)), ([int]($hgt * $scale))
    $g = [Drawing.Graphics]::FromImage($big); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($src, 0, 0, $big.Width, $big.Height); $g.Dispose()
    $src.Dispose(); $src = $big
  }
  $ms = New-Object IO.MemoryStream; $src.Save($ms, [Drawing.Imaging.ImageFormat]::Bmp); $src.Dispose()
  $ras = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
  $ws = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForWrite($ras); $ws.Write($ms.ToArray(), 0, $ms.Length); $ws.Flush(); $ras.Seek(0)
  $dec = AwaitW ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($ras)) ([Windows.Graphics.Imaging.BitmapDecoder])
  $sbm = AwaitW ($dec.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
  $ocr = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
  if ($null -eq $ocr) { throw 'no Windows OCR language installed' }
  $res = AwaitW ($ocr.RecognizeAsync($sbm)) ([Windows.Media.Ocr.OcrResult])
  $out = New-Object System.Collections.ArrayList; $li = 0
  foreach ($line in $res.Lines) {
    foreach ($wd in $line.Words) { $b = $wd.BoundingRect; [void]$out.Add(@{ text = $wd.Text; x = ($l + $b.X / $scale); y = ($t + $b.Y / $scale); w = ($b.Width / $scale); h = ($b.Height / $scale); line = $li }) }
    $li++
  }
  , $out
}
function Norm-Word([string]$s) { ($s.ToLower() -replace '[^\p{L}\p{N}]', '') }
# Small text is often misread into letters of the same shape ("Item 10" as "hem IO"). Both sides are
# folded the same way. A word that is only digits never is: row 7 must not become row 1.
function Look-Alike([string]$s) { if ($s -match '^\d*$') { return $s }; (((($s -replace 'rn', 'm') -replace '0', 'o') -replace '[1l|]', 'i') -replace 'it', 'h') }
function Edit-Close([string]$a, [string]$b) {  # true when the words differ by at most one character
  if ($a.Length -lt 4 -or $b.Length -lt 4 -or [Math]::Abs($a.Length - $b.Length) -gt 1) { return $false }
  $i = 0; while ($i -lt [Math]::Min($a.Length, $b.Length) -and $a[$i] -eq $b[$i]) { $i++ }
  $ra = $a.Substring($i); $rb = $b.Substring($i)
  if ($ra.Length -eq $rb.Length) { return ($ra.Substring(1) -eq $rb.Substring(1)) }
  if ($ra.Length -gt $rb.Length) { return ($ra.Substring(1) -eq $rb) } else { return ($rb.Substring(1) -eq $ra) }
}
# Every place the phrase appears, best match first, then top-to-bottom, left-to-right.
function Find-Text-Boxes($words, [string]$phrase) {
  $pw = @(($phrase.ToLower() -split '\s+') | ForEach-Object { Norm-Word $_ } | Where-Object { $_ })
  if ($pw.Count -eq 0) { return @() }
  $nw = @($words | ForEach-Object { Norm-Word $_.text })
  $hits = New-Object System.Collections.ArrayList
  for ($i = 0; $i -le $words.Count - $pw.Count; $i++) {
    $score = 0; $ok = $true
    for ($j = 0; $j -lt $pw.Count; $j++) {
      if ($words[$i + $j].line -ne $words[$i].line) { $ok = $false; break }
      if ($nw[$i + $j] -eq $pw[$j]) { $score += 2 } elseif ((Edit-Close $nw[$i + $j] $pw[$j]) -or ($pw[$j].Length -gt 1 -and (Look-Alike $nw[$i + $j]) -eq (Look-Alike $pw[$j]))) { $score += 1 } else { $ok = $false; break }
    }
    if (-not $ok) { continue }
    $seg = @($words[$i..($i + $pw.Count - 1)])
    $x0 = ($seg | ForEach-Object { $_.x } | Measure-Object -Minimum).Minimum; $y0 = ($seg | ForEach-Object { $_.y } | Measure-Object -Minimum).Minimum
    $x1 = ($seg | ForEach-Object { $_.x + $_.w } | Measure-Object -Maximum).Maximum; $y1 = ($seg | ForEach-Object { $_.y + $_.h } | Measure-Object -Maximum).Maximum
    [void]$hits.Add(@{ text = (($seg | ForEach-Object { $_.text }) -join ' '); x = [int]$x0; y = [int]$y0; w = [int]($x1 - $x0); h = [int]($y1 - $y0); cx = [int](($x0 + $x1) / 2); cy = [int](($y0 + $y1) / 2); score = ($score / (2.0 * $pw.Count)) })
  }
  @($hits | Sort-Object @{ Expression = { -$_.score } }, @{ Expression = { $_.y } }, @{ Expression = { $_.x } })
}
# The area to read: the named window (brought to the front so nothing covers it), else the front window.
function Screen-Region($req) {
  if ($req.target) { $w = Bring-To-Front $req.target } else { $w = Front-Window }
  if ($null -eq $w) { throw 'no window to look at' }
  $r = New-Object NeoWin+RECT; [void][NeoWin]::GetWindowRect($w.h, [ref]$r)
  $scr = [System.Windows.Forms.Screen]::FromHandle($w.h).Bounds
  $l = [Math]::Max($r.L, $scr.X); $t = [Math]::Max($r.T, $scr.Y)
  $rr = [Math]::Min($r.R, $scr.X + $scr.Width); $bb = [Math]::Min($r.B, $scr.Y + $scr.Height)
  @{ win = $w; l = $l; t = $t; w = ($rr - $l); h = ($bb - $t) }
}
function Find-On-Screen($reg, [string]$text) {
  foreach ($scale in @(1.0, 2.0)) {
    $words = Ocr-Words $reg.l $reg.t $reg.w $reg.h $scale
    $hits = @(Find-Text-Boxes $words $text)
    if ($hits.Count -gt 0) { return @{ hits = $hits; words = $words } }
  }
  @{ hits = @(); words = $words }
}
function Do-ScreenFind($req) {
  $text = [string]$req.text; if (-not $text.Trim()) { throw 'which text should I look for?' }
  $reg = Screen-Region $req
  $f = Find-On-Screen $reg $text
  @{ window = $reg.win.title; count = $f.hits.Count; matches = @($f.hits | Select-Object -First 8 | ForEach-Object { @{ text = $_.text; x = $_.cx; y = $_.cy; width = $_.w; height = $_.h } }) }
}
function Do-ScreenClick($req) {
  $text = [string]$req.text; if (-not $text.Trim()) { throw 'which text should I click?' }
  $reg = Screen-Region $req
  [void](Check-Foreground-Safe)
  $f = Find-On-Screen $reg $text
  if ($f.hits.Count -eq 0) { throw ("I can't see the text '" + $text + "' in " + $reg.win.title + ". It may be hidden, scrolled off, too small, or part of a picture") }
  $nth = if ($req.nth) { [Math]::Max(1, [int]$req.nth) } else { 1 }
  if ($nth -gt $f.hits.Count) { throw ("I only see " + $f.hits.Count + " place(s) with '" + $text + "'") }
  $h = $f.hits[$nth - 1]
  $before = (Squash (($f.words | ForEach-Object { $_.text }) -join ' '))
  switch ($req.button) { 'right' { [NeoInput]::RightClick($h.cx, $h.cy) } 'double' { [NeoInput]::DoubleClick($h.cx, $h.cy) } default { [NeoInput]::Click($h.cx, $h.cy) } }
  Start-Sleep -Milliseconds 800
  $after = ''
  try { $after = Squash ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0 | ForEach-Object { $_.text }) -join ' ') } catch { }
  @{ clicked = $true; text = $h.text; x = $h.cx; y = $h.cy; matches = $f.hits.Count; window = $reg.win.title; changed = ($after -ne $before); how = $(if ($req.button) { $req.button } else { 'left' }) }
}

# ---------------------------------------------------------------- common icons
# Icons have no words for OCR to read, but apps still give most of them a name ("Search", "Settings",
# "More options") that UI Automation exposes. People say "magnifying glass" or "three dots"; this maps
# what people say to what apps call it. Each line: what people say => what apps label it.
$iconLines = @(
 'search|magnifying glass|magnifier|lens|find => search|find|search box|magnify|find in page|search or enter',
 'settings|gear|cog|cogwheel|preferences|options|wheel => settings|options|preferences|gear|configure|setup',
 'close|x|cross|exit|dismiss => close|close tab|dismiss|cancel|exit|close window',
 'minimize|minus|dash|underscore => minimize|minimise',
 'maximize|full screen|fullscreen|square|expand window => maximize|restore down|restore|full screen|enter full screen',
 'menu|hamburger|hamburger menu|three lines|navigation menu|burger => menu|navigation|open navigation|main menu|hamburger|open pane|navigation view',
 'more|three dots|ellipsis|ellipsis menu|dots|kebab|overflow|overflow menu|more options => more|more options|more actions|overflow|see more|options|see more options',
 'add|plus|new|create => add|new|create|new tab|add new tab|plus|add new',
 'delete|trash|trash can|bin|recycle bin|garbage|remove => delete|remove|trash|recycle bin|clear|discard',
 'back|back arrow|left arrow|previous page => back|navigate back|go back|back button|previous',
 'forward|forward arrow|right arrow|next page => forward|navigate forward|go forward|next',
 'up|up arrow|parent folder|up one level => up|navigate up|parent|up one level|move up',
 'home|house|home page|start page => home|start|home page',
 'refresh|reload|circular arrow|reload page|update page => refresh|reload|refresh page|reload this page',
 'share|share icon => share|send to|share this',
 'star|favorite|favourite|bookmark|favorites => favorite|favourite|favorites|bookmark|bookmarks|star|add to favorites',
 'heart|like|love => like|love|heart|favorite|add to favorites',
 'bell|notification|notifications|alerts => notifications|notification|alerts|bell|notification center',
 'edit|pencil|pen|write|rename => edit|rename|pencil|compose|write|modify|edit mode',
 'save|floppy|floppy disk|disk => save|save as|floppy|save all',
 'copy|duplicate => copy|duplicate|copy link|copy to clipboard',
 'paste|clipboard => paste|clipboard|paste from clipboard',
 'cut|scissors => cut',
 'undo|undo arrow => undo',
 'redo|redo arrow => redo',
 'download|downloads|download arrow|download icon => download|downloads|save',
 'upload => upload|attach|add file',
 'print|printer => print|printer',
 'folder|directory|file explorer => folder|folders|file explorer|browse|open folder',
 'file|document|new file|new document => file|document|new file|new document|new',
 'open|open file => open|open file|browse|open folder',
 'play|play button|triangle => play|start|resume|play video',
 'pause|pause button => pause',
 'stop|stop button => stop',
 'next|next track|skip|fast forward => next|next track|skip|fast forward|skip forward',
 'previous|previous track|rewind|skip back => previous|previous track|rewind|skip back',
 'volume|speaker|sound => volume|speaker|sound|mute|unmute',
 'mute|muted|unmute => mute|unmute|volume',
 'mic|microphone|voice => microphone|mic|voice|dictate|speak|record|voice typing',
 'camera|take photo => camera|take photo|photo|capture|take picture',
 'video|video camera|record => video|record|video call|camera',
 'wifi|wi-fi|wireless => wi-fi|wifi|wireless|network|internet',
 'bluetooth => bluetooth',
 'battery|power saver => battery|power|battery saver|battery status',
 'lock|padlock|secure => lock|secure|privacy|security|lock screen',
 'user|person|profile|account|avatar|people => account|profile|user|avatar|sign in|your profile|user avatar|people|account manager',
 'info|information|about => info|information|about|details|more info',
 'help|question mark|support => help|help and support|question|get help|support',
 'warning|exclamation|alert => warning|alert|exclamation|important',
 'check|tick|checkmark|ok|done => ok|done|apply|accept|check|confirm|save',
 'filter|funnel => filter|filters|filter by',
 'sort|sort by|order => sort|sort by|order|arrange',
 'zoom in|magnify in|bigger => zoom in|increase zoom|zoom|make bigger',
 'zoom out|smaller => zoom out|decrease zoom|make smaller',
 'mail|envelope|email|inbox => mail|email|inbox|envelope|new mail|messages',
 'calendar|date => calendar|date|schedule',
 'clock|time|alarm|timer => clock|time|alarm|timer|alarms|stopwatch',
 'link|chain|hyperlink => link|insert link|copy link|hyperlink|add link',
 'attach|paperclip|attachment => attach|attachment|attach file|paperclip',
 'send|paper plane|submit => send|submit|post|reply',
 'expand|chevron|dropdown|arrow down|show more => expand|collapse|dropdown|show more|expand all|drop down',
 'sidebar|panel|side panel => sidebar|toggle sidebar|pane|show panel|side panel|navigation pane',
 'pin|pushpin|unpin => pin|unpin|pin to|pin to start|pin tab',
 'eye|visibility|show password|hide => show|hide|visibility|reveal|show password|toggle visibility',
 'location|map pin|map|gps => location|map|where|find my location',
 'cloud|onedrive|sync => cloud|onedrive|sync|synchronize|backup',
 'brightness|sun|light => brightness|light|display',
 'moon|dark mode|night mode|theme => dark mode|night light|theme|dark|night mode',
 'power|power button|shut down|shutdown => power|shut down|sleep|restart|power options',
 'bold => bold', 'italic => italic', 'underline => underline',
 'list|bullets|bullet list|numbering => list|bullets|bulleted list|numbering|numbered list',
 'emoji|smiley|emoticon => emoji|emoticon|smiley|emoji panel',
 'translate|translation|language => translate|translation|language',
 'new window|add window => new window|open in new window',
 'new tab|add tab => new tab|add new tab|add tab|plus',
 'history|recent => history|recent|recent files|recently closed',
 'cast|screen cast|project => cast|project|connect|screen mirroring',
 'game|controller|gamepad => game|games|gaming|controller|xbox'
)
$script:iconMap = $null
function Icon-Map {
  if ($script:iconMap) { return $script:iconMap }
  $m = New-Object System.Collections.ArrayList
  foreach ($l in $iconLines) { $p = $l -split ' => '; [void]$m.Add(@{ say = @($p[0] -split '\|'); names = @($p[1] -split '\|') }) }
  $script:iconMap = $m; $m
}
function Strip-Icon-Words([string]$s) {
  $w = @(($s.ToLower() -replace '[^a-z0-9\- ]', ' ') -split '\s+' | Where-Object { $_ -and $_ -notin @('the', 'a', 'an', 'this', 'that', 'icon', 'button', 'symbol', 'sign', 'image', 'picture', 'logo', 'on', 'of') })
  ($w -join ' ')
}
# The name as given first, then the names apps use for that icon.
function Expand-Names([string]$want) {
  $w = $want.Trim().ToLower(); $core = Strip-Icon-Words $w
  $out = New-Object System.Collections.ArrayList
  [void]$out.Add($w); if ($core -and $core -ne $w) { [void]$out.Add($core) }
  $bare = ($core -replace ' (link|tab|checkbox|box|field|menu|option|item)$', ''); if ($bare -and -not $out.Contains($bare)) { [void]$out.Add($bare) }
  foreach ($e in (Icon-Map)) { if ($e.say -contains $core -or $e.say -contains $w) { foreach ($n in $e.names) { if (-not $out.Contains($n)) { [void]$out.Add($n) } } } }
  @($out)
}

# ---------------------------------------------------------------- go back / forward / up
function Do-Nav($req) {
  $dir = [string]$req.direction
  if ($dir -notin @('back', 'forward', 'up')) { throw 'direction must be back, forward or up' }
  $w = if ($req.target) { Bring-To-Front $req.target } else { Front-Window }
  if ($null -eq $w) { throw 'no window to navigate' }
  $reg = Screen-Region @{ target = $null }
  $beforeTitle = $w.title
  $beforeText = ''; try { $beforeText = Squash ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0 | ForEach-Object { $_.text }) -join ' ') } catch { }
  $how = $null
  $root = [Windows.Automation.AutomationElement]::FromHandle($w.h)
  $names = @(Expand-Names $dir)
  $els = Ui-Elements $root 400
  $btn = $null
  foreach ($cand in $names) {
    $btn = $els | Where-Object { $_.type -eq 'Button' -and (($_.name -and $_.name.ToLower() -eq $cand) -or ($_.id -and ($_.id.ToLower() -replace 'button$', '') -eq $cand) -or ($_.name -and $_.name.ToLower().StartsWith($cand + ' '))) } | Select-Object -First 1
    if ($btn) { break }
  }
  $pat = $null
  if ($btn -and $btn.el.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke(); $how = "the app's " + $dir + " button" }
  else {
    $vk = switch ($dir) { 'back' { 0x25 } 'forward' { 0x27 } default { 0x26 } }
    [NeoInput]::Vk(0x12, $false, $false); [NeoInput]::Vk([uint16]$vk, $false, $true); [NeoInput]::Vk([uint16]$vk, $true, $true); [NeoInput]::Vk(0x12, $true, $false)
    $how = 'Alt+' + $(switch ($dir) { 'back' { 'Left' } 'forward' { 'Right' } default { 'Up' } })
  }
  Start-Sleep -Milliseconds 900
  $w2 = Win-Info ([NeoInput]::GetForegroundWindow())
  $afterText = ''; try { $afterText = Squash ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0 | ForEach-Object { $_.text }) -join ' ') } catch { }
  @{ direction = $dir; how = $how; window = $w2.title; was = $beforeTitle; changed = (($afterText -ne $beforeText) -or ($w2.title -ne $beforeTitle)) }
}

# Click at a screen position (found by the vision model), then say whether the screen changed.
function Do-ClickAt($req) {
  $reg = Screen-Region $req
  [void](Check-Foreground-Safe)
  $x = [int]$req.x; $y = [int]$req.y
  if ($x -lt $reg.l -or $x -gt ($reg.l + $reg.w) -or $y -lt $reg.t -or $y -gt ($reg.t + $reg.h)) { throw 'that point is outside the window' }
  $before = ''; try { $before = Squash ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0 | ForEach-Object { $_.text }) -join ' ') } catch { }
  switch ($req.button) { 'right' { [NeoInput]::RightClick($x, $y) } 'double' { [NeoInput]::DoubleClick($x, $y) } default { [NeoInput]::Click($x, $y) } }
  Start-Sleep -Milliseconds 800
  $after = ''; try { $after = Squash ((Ocr-Words $reg.l $reg.t $reg.w $reg.h 1.0 | ForEach-Object { $_.text }) -join ' ') } catch { }
  @{ clicked = $true; x = $x; y = $y; window = $reg.win.title; changed = ($after -ne $before) }
}

# Screenshot of a window (brought to the front) with where it sits on screen, so a position found
# in the picture can be turned back into a screen position.
function Do-WindowShot($req) {
  $reg = Screen-Region $req
  $bmp = New-Object Drawing.Bitmap $reg.w, $reg.h
  $g = [Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($reg.l, $reg.t, 0, 0, $bmp.Size); $g.Dispose()
  $res = Save-Image $bmp $req.path ([int]$req.max_width)
  $res.left = $reg.l; $res.top = $reg.t; $res.region_width = $reg.w; $res.region_height = $reg.h; $res.window = $reg.win.title
  $res
}

function Do-Ui($req) {
  # Reading controls and pressing buttons (UI Automation patterns) works without the window in
  # front; it is brought forward only for a text-box focus or a mouse-click fallback.
  $labels = [NeoLabels]::Active; $num = $script:numbered
  if ($labels) { [NeoLabels]::HideLabels() }
  if ($req.number -and $num -and $labels) {
    $k = [int]$req.number; if ($k -lt 1 -or $k -gt $num.items.Count) { throw ("the numbers go from 1 to " + $num.items.Count) }
    [void](Raise $num.win); $it = $num.items[$k - 1]; $script:numbered = $null
    if ($it.e) { return Press-Control $it.e $num.win $req.target }
    [NeoInput]::Click($it.cx, $it.cy); return @{ done = $true; how = 'clicked'; control = $it.name; type = 'Text'; window = $num.win.title }
  }
  if ($req.number) { $req | Add-Member -Force NoteProperty name ([string]$req.number) }
  $w = if ($req.target) { Find-Window $req.target } else { Front-Window $true }
  if ($null -eq $w) { throw ("no open window matches '" + $req.target + "'") }
  if ($req.nth -and $req.kind) {
    if (-not $kindTypes.ContainsKey([string]$req.kind)) { throw ("I don't know how to count '" + $req.kind + "'") }
    # A page still loading has no videos or results yet: look again for a few seconds before giving up.
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
      $win = [Windows.Automation.AutomationElement]::FromHandle($w.h)
      $list = @(Kind-List $win ([string]$req.kind) $w.app)
      $below = $list.Count -eq 0
      if ($below) { $list = @(Kind-List $win ([string]$req.kind) $w.app $true) }
      $k = if ([int]$req.nth -lt 0) { $list.Count } else { [int]$req.nth }
      $limit = if ($list.Count -eq 0) { 6000 } else { 2000 }
      if (($list.Count -gt 0 -and $k -le $list.Count) -or $browsers -notcontains $w.app -or $sw.ElapsedMilliseconds -gt $limit) { break }
      Start-Sleep -Milliseconds 300
    }
    if ($list.Count -eq 0) { throw ("I can't see any " + $req.kind + " in " + $w.title + ". Say 'show numbers' and I'll number what can be clicked") }
    if ($k -gt $list.Count) { throw ("I can only see " + $list.Count + " of those in " + $w.title) }
    if ($below) { Show-Control $list[$k - 1] }
    return Press-Control $list[$k - 1] $w $req.target
  }
  $root = [Windows.Automation.AutomationElement]::FromHandle($w.h)
  if ($req.action -eq 'elements') {
    $els = Ui-Elements $root 120
    return @{ window = $w.title; app = $w.app; elements = @($els | ForEach-Object { @{ name = $_.name; type = $_.type } }) }
  }
  $want = ([string]$req.name).Trim().ToLower()
  if (-not $want) { throw 'which control? give its name' }
  $els = Page-Elements $root 1500 $w.app
  $cands = Expand-Names $want
  $hit = Best-Control $els $cands $want
  # With nothing on the page yet, only the browser's own buttons are left. Those need their exact
  # name: "settings" said about the page must not open the "Settings and more" menu.
  if ($hit -and $script:pageEmpty) {
    $own = Plain ($hit.name -replace '\s*\([^)]*\)', '')
    if (@($cands | Where-Object { (Plain $_) -eq $own }).Count -eq 0) { $hit = $null }
  }
  if (-not $hit) {  # further down a list or page: bring it into view, then press it
    $hit = Best-Control @((Ui-Elements $root 3000 $false $true) | Where-Object { $_.off }) @($cands | Select-Object -First 2) $want
    if ($hit) {
      $sp = $null
      try { if ($hit.el.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern, [ref]$sp)) { Show-Control $hit }; if ($hit.el.Current.IsOffscreen) { $hit = $null } } catch { $hit = $null }
    }
  }
  if (-not $hit) {
    foreach ($c in $cands) { if ($script:greyed.ContainsKey((Plain $c))) { throw ("'" + $req.name + "' is greyed out in " + $w.title + " right now, so it can't be clicked") } }
    # No named control: read the pixels, find the word and click it.
    if ($req.action -eq 'click') {
      $keys = @{ 'enter' = 0x0D; 'return' = 0x0D; 'escape' = 0x1B; 'esc' = 0x1B; 'tab' = 0x09; 'space' = 0x20; 'spacebar' = 0x20; 'backspace' = 0x08; 'delete key' = 0x2E }
      if ($keys.ContainsKey($want)) { if ($req.target) { [void](Bring-To-Front $req.target) }; [NeoInput]::Vk([uint16]$keys[$want], $false, $false); [NeoInput]::Vk([uint16]$keys[$want], $true, $false); return @{ done = $true; how = 'pressed the key'; control = $want; type = 'Key'; window = $w.title } }
      try { $r = Do-ScreenClick @{ text = $req.name; target = $req.target; nth = 1 }; $r.how = 'clicked the text on screen'; return $r }
      catch {
        if ($script:pageEmpty) { throw ("the page in " + $w.title + " is empty or still loading, so I can't find '" + $req.name + "' yet. Try again in a moment") }
        throw ("I can't find a control called '" + $req.name + "' in " + $w.title + ", and " + $_.Exception.Message)
      }
    }
    throw ("I can't find a control called '" + $req.name + "' in " + $w.title)
  }
  $e = $hit.el
  if ($req.action -eq 'focus') { [void](Raise $w); $e.SetFocus(); return @{ focused = $hit.name; type = $hit.type; window = $w.title } }
  Press-Control $hit $w $req.target
}
function Show-Control($hit) {  # scroll it into view and wait until it is there
  $sp = $null
  if (-not $hit.el.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern, [ref]$sp)) { return }
  $sp.ScrollIntoView()
  for ($i = 0; $i -lt 15; $i++) { Start-Sleep -Milliseconds 100; if (-not $hit.el.Current.IsOffscreen) { break } }
  Start-Sleep -Milliseconds 100
}
function Press-Control($hit, $w, $target) {
  $e = $hit.el; $how = 'clicked'
  $pat = $null
  $physical = {
    if ([NeoInput]::GetForegroundWindow() -ne $w.h) { [void](Raise $w) }
    $r = $e.Current.BoundingRectangle; $k = [NeoWin]::Stretch($w.h)
    if ($k -ne 1.0) { $r = Real-Rect $e $r $e.Current.NativeWindowHandle $e.GetRuntimeId() $w.h $k }
    if ($r.IsEmpty) { throw ("'" + $hit.name + "' can't be clicked") }
    [NeoInput]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
  }
  # A control can offer a pattern and still refuse it right now ("Operation is not valid due to the
  # current state of the object"); then press it with the mouse like a person would.
  $si = $null
  try {
    if ($hit.type -in @('RadioButton', 'TabItem') -and $e.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$si)) {
      $si.Select(); $how = 'selected'; Start-Sleep -Milliseconds 120
      if (-not $si.Current.IsSelected) { & $physical; $how = 'clicked' }
    }
    elseif ($e.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke(); $how = 'pressed' }
    elseif ($e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$pat)) { $pat.Toggle(); $how = 'toggled' }
    elseif ($e.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pat)) { $pat.Select(); $how = 'selected' }
    elseif ($hit.type -in @('Edit', 'ComboBox', 'Document')) { & $physical }
    elseif ($e.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pat)) { $pat.Expand(); $how = 'opened' }
    else { & $physical }
  } catch {
    & $physical; $how = 'clicked'
  }
  @{ done = $true; how = $how; control = $hit.name; type = $hit.type; window = $w.title }
}

function Do-Locate($req) {
  $w = if ($req.target) { Find-Window $req.target } else { User-Windows $false | Select-Object -First 1 }
  if ($null -eq $w) { throw ("no open window matches '" + $req.target + "'") }
  $r = New-Object NeoWin+RECT; [void][NeoWin]::GetWindowRect($w.h, [ref]$r)
  $scr = [System.Windows.Forms.Screen]::FromHandle($w.h)
  $state = if ([NeoWin]::IsIconic($w.h)) { 'minimized' } elseif ([NeoInput]::IsZoomed($w.h)) { 'maximized' } else { 'normal' }
  @{ title = $w.title; app = $w.app; x = $r.L; y = $r.T; width = ($r.R - $r.L); height = ($r.B - $r.T); state = $state
     in_front = ([NeoInput]::GetForegroundWindow() -eq $w.h); screen = $scr.DeviceName }
}

function Do-Arrange($req) {
  $w = if ($req.target) { Find-Window $req.target } else { User-Windows $false | Select-Object -First 1 }
  if ($null -eq $w) { throw ("no open window matches '" + $req.target + "'") }
  [void][NeoWin]::ShowWindow($w.h, 9)
  $a = [System.Windows.Forms.Screen]::FromHandle($w.h).WorkingArea
  $hw = [int]($a.Width / 2); $hh = [int]($a.Height / 2)
  $box = switch ($req.how) {
    'left' { @($a.X, $a.Y, $hw, $a.Height) }
    'right' { @(($a.X + $hw), $a.Y, $hw, $a.Height) }
    'top' { @($a.X, $a.Y, $a.Width, $hh) }
    'bottom' { @($a.X, ($a.Y + $hh), $a.Width, $hh) }
    'center' { @(($a.X + [int]($a.Width * 0.15)), ($a.Y + [int]($a.Height * 0.1)), [int]($a.Width * 0.7), [int]($a.Height * 0.8)) }
    'maximize' { [void][NeoWin]::ShowWindow($w.h, 3); $null }
    default { throw 'how must be left, right, top, bottom, center or maximize' }
  }
  if ($box) { [void][NeoInput]::SetWindowPos($w.h, [IntPtr]::Zero, $box[0], $box[1], $box[2], $box[3], 0x0044) }
  @{ done = $true; title = $w.title; how = $req.how }
}


# ---------------------------------------------------------------- opening apps
# An installed app by the name on the Start menu. Only names Windows itself lists can be opened.
$script:startApps = $null
function Do-FindApp($req) {
  $want = Plain ([string]$req.name); if (-not $want) { throw 'which app?' }
  if ($null -eq $script:startApps) { $script:startApps = @(Get-StartApps | Where-Object { $_.Name -notmatch '(?i)uninstall|readme|release notes|documentation|website' -and $_.AppID -notmatch '^https?:' }) }
  $best = $null; $top = 0; $ww = @($want -split ' ')
  foreach ($a in $script:startApps) {
    $n = Plain $a.Name; $sc = 0
    if ($n -eq $want) { $sc = 100 } elseif (($n -replace ' ', '') -eq ($want -replace ' ', '')) { $sc = 96 }
    elseif ($n.StartsWith($want + ' ')) { $sc = 80 } elseif ((' ' + $n + ' ').Contains(' ' + $want + ' ')) { $sc = 70 }
    elseif ($ww.Count -eq 1 -and @($n -split ' ' | Where-Object { Edit-Close $_ $want }).Count -gt 0) { $sc = 55 }
    if ($sc -gt 0) { $sc -= [Math]::Min(9, $n.Length / 10) }
    if ($sc -gt $top) { $top = $sc; $best = $a }
  }
  if (-not $best) { throw ("there's no installed app called '" + $req.name + "'") }
  @{ id = $best.AppID; name = $best.Name }
}
$script:beforeOpen = @()
# Already open: bring it forward. Otherwise remember which windows exist, so the new one can be recognised.
function Do-OpenPrep($req) {
  $script:beforeOpen = @([NeoWin]::Windows($true))
  if ($req.new) { return @{ open = $false } }
  $w = Find-Window ([string]$req.name)
  if ($null -eq $w -or $browsers -contains $w.app) { return @{ open = $false } }
  [void](Raise $w); @{ open = $true; title = $w.title }
}
function Do-OpenWait($req) {
  for ($i = 0; $i -lt 60; $i++) {
    $w = User-Windows $false | Where-Object { $script:beforeOpen -notcontains $_.h } | Select-Object -First 1
    if ($null -eq $w -and $i -ge 4) {  # browsers often add a tab to a window that was already there
      $f = Win-Info ([NeoInput]::GetForegroundWindow()); $m = Find-Window ([string]$req.name)
      if ($m -and $m.h -eq $f.h) { $w = $m } elseif ($m -and $i -ge 12) { $w = $m }
    }
    if ($w) { Start-Sleep -Milliseconds 350; try { [void](Raise $w) } catch { }; return @{ seen = $true; title = $w.title } }
    Start-Sleep -Milliseconds 150
  }
  @{ seen = $false }
}

# ---------------------------------------------------------------- typing with proof
# Reads the text of the focused control (Value or Text pattern); for consoles / terminals, of the
# window's own text area. $null when the app exposes nothing to read.
function Focused-Text {
  try {
    $f = [Windows.Automation.AutomationElement]::FocusedElement
    $p = $null
    if ($f) {
      if ($f.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) {
        $v = [string]$p.Current.Value; $tp = $null
        # Browsers cut this value at 10,000 characters; the document range has all of it.
        if ($v.Length -ge 9000 -and $f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$tp)) { $d = [string]$tp.DocumentRange.GetText(2000000); if ($d.Length -gt $v.Length) { return $d } }
        return $v
      }
      if ($f.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { return [string]$p.DocumentRange.GetText(300000) }
    }
    $h = [NeoInput]::GetForegroundWindow()
    $root = [Windows.Automation.AutomationElement]::FromHandle($h)
    $cond = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::IsTextPatternAvailableProperty, $true)
    $e = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $cond)
    if ($e -and $e.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { return [string]$p.DocumentRange.GetText(300000) }
  } catch { }
  $null
}
function Squash([string]$s) { (($s -replace '\s+', '')) }
function Landed([string]$typed, $after) {
  if ($null -eq $after) { return $null }
  $t = Squash $typed; if ($t.Length -gt 30) { $t = $t.Substring($t.Length - 30) }
  (Squash $after).Contains($t)
}
# Types $t, then checks that it arrived. If it did not, pastes it instead (works in apps that drop
# synthetic keystrokes), and checks again. Returns 'yes', 'unknown' (app shows no text to read), or throws.
function Type-Verified([string]$t, [string]$where) {
  $script:lastEdit = $null; $h = [NeoInput]::GetForegroundWindow(); $term = [NeoWin]::IsTerminal($h)
  $was = $null; if (-not $term) { try { $was = Edit-Text (Focused) } catch { } }
  $r = Type-Checked $t $where
  if ($r -eq 'yes' -and $null -ne $was) { try { $script:lastEdit = Remember-Edit $h $was (Edit-Text (Focused)) $t } catch { } }
  $r
}
function Type-Checked([string]$t, [string]$where) {
  $before = Focused-Text
  Type-Text $t
  # A long document takes a moment to report its new text. Asking too early once made Neo paste
  # the same words again.
  $sw = [Diagnostics.Stopwatch]::StartNew()
  do {
    Start-Sleep -Milliseconds 200
    $after = Focused-Text
    $ok = Landed $t $after
    if ($ok -and $after -ceq $before) { $ok = $false }
  } while ($ok -eq $false -and $sw.ElapsedMilliseconds -lt 3000)
  if ($ok -and $t.Length -gt 100) {
    # The end of a passage can look like an earlier part of it, so also wait for the full length.
    # Typing over a selection never reaches it: then 1.5 s without any change is the end.
    $goal = ('' + $before).Length + (Squash $t).Length; $still = 0; $sw.Restart()
    while ($after.Length -lt $goal -and $still -lt 1500 -and $sw.ElapsedMilliseconds -lt 10000) {
      $was = $after; Start-Sleep -Milliseconds 200; $after = Focused-Text
      if ($was -ceq $after) { $still += 200 } else { $still = 0 }
    }
  }
  if ($ok -eq $true) { return 'yes' }
  if ($null -eq $ok) { return 'unknown' }
  $grew = ($after.Length -gt ($before + '').Length + 1)
  if ($grew) { throw ("only part of the text reached " + $where + "; I stopped so I don't type it twice") }
  if (('' + $before).Length -gt 20000) { return 'unknown' }
  $saved = $null; try { $saved = Get-Clipboard -Raw } catch { }
  try {
    Set-Clipboard -Value $t
    [NeoInput]::Vk(0x11, $false, $false); [NeoInput]::Vk(0x56, $false, $false); [NeoInput]::Vk(0x56, $true, $false); [NeoInput]::Vk(0x11, $true, $false)
    Start-Sleep -Milliseconds 500
  } finally { if ($null -ne $saved -and $saved -ne '') { try { Set-Clipboard -Value $saved } catch { } } }
  $after = Focused-Text
  # The same words may have been there all along (an address already in the address bar).
  if ((Landed $t $after) -eq $true -and $after -cne $before) { return 'yes' }
  throw ("I tried typing and pasting, but the text did not appear in " + $where + ". The window may not accept input from Neo (an app running as administrator blocks it)")
}
$shellApps = @('cmd', 'command prompt', 'powershell', 'terminal', 'windows terminal', 'pwsh')
$dangerousShell = '(?i)\b(rm\s+-r|rmdir\s+/s|rd\s+/s|del\s+(/[sfq]\s*)+|erase\s+/|format\s+[a-z]:|diskpart|shutdown|restart-computer|stop-computer|remove-item\b.*-recurse|reg\s+delete|bcdedit|cipher\s+/w|takeown|icacls\s+.*\/grant|net\s+user|curl\b.*\|\s*(sh|bash|iex)|iex\b|invoke-expression|invoke-webrequest\b.*\|\s*iex|:\(\)\s*\{)'

# ---------------------------------------------------------------- app_type
$launchExe = @{ notepad = 'notepad.exe'; calculator = 'calc.exe'; calc = 'calc.exe'; paint = 'mspaint.exe'; wordpad = 'write.exe'; cmd = 'cmd.exe'; 'command prompt' = 'cmd.exe'; powershell = 'powershell.exe'; pwsh = 'powershell.exe'; terminal = 'wt.exe'; 'windows terminal' = 'wt.exe' }
$calcKeys = @{ '+' = 0x6B; '-' = 0x6D; '*' = 0x6A; '/' = 0x6F; '.' = 0x6E; '=' = 0x0D; '%' = 0; '(' = 0; ')' = 0 }
function Calc-Normalize([string]$t) {
  $t = ' ' + $t.ToLower() + ' '
  foreach ($pair in @(@(' plus ', '+'), @(' minus ', '-'), @(' times ', '*'), @(' multiplied by ', '*'), @(' into ', '*'), @(' x ', '*'),
                     @(' divided by ', '/'), @(' over ', '/'), @(' point ', '.'), @(' equals ', '='), @(' equal ', '='), @(' squared', '*'))) { $t = $t.Replace($pair[0], $pair[1]) }
  -join ($t.ToCharArray() | Where-Object { '0123456789+-*/.='.Contains([string]$_) })
}
function Calc-Display($root) {
  try {
    $e = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::AutomationIdProperty, 'CalculatorResults')))
    if ($e) { return ($e.Current.Name -replace '^Display is\s*', '') }
  } catch { }
  $null
}
function Do-AppType($req) {
  $app = ([string]$req.app).Trim().ToLower()
  if (-not $app) { throw 'which app should I type into?' }
  $text = [string]$req.text
  if ($text.Length -eq 0) { throw 'nothing to type' }
  $launched = $false
  $w = Find-Window $app
  if ($null -eq $w) {
    $exe = $launchExe[$app]; if (-not $exe) { $exe = $app }
    try { Start-Process $exe } catch { throw ("I couldn't start '" + $app + "'") }
    $launched = $true
    for ($i = 0; $i -lt 40 -and $null -eq $w; $i++) { Start-Sleep -Milliseconds 300; $w = Find-Window $app }
    if ($null -eq $w) { throw ("'" + $app + "' didn't open a window in time") }
    Start-Sleep -Milliseconds 900
  }
  $w = Bring-To-Front $app
  $root = [Windows.Automation.AutomationElement]::FromHandle($w.h)
  $isCalc = ($w.app -eq 'CalculatorApp') -or ($w.title -match 'Calculator')
  if ($isCalc) {
    $expr = Calc-Normalize $text
    if (-not $expr) { throw "I can only enter numbers and + - * / in the Calculator" }
    if ($req.submit -ne $false -and -not $expr.EndsWith('=')) { $expr += '=' }
    [NeoInput]::Vk(0x1B, $false, $false); [NeoInput]::Vk(0x1B, $true, $false); Start-Sleep -Milliseconds 150  # Esc clears the entry
    foreach ($ch in $expr.ToCharArray()) {
      $vk = if ($ch -match '[0-9]') { [int][char]$ch } else { [int]$calcKeys["$ch"] }
      if ($vk -eq 0) { continue }
      [NeoInput]::Vk([uint16]$vk, $false, $false); [NeoInput]::Vk([uint16]$vk, $true, $false); Start-Sleep -Milliseconds 70
    }
    Start-Sleep -Milliseconds 400
    return @{ typed = $expr.Length; into = $w.title; app = 'calculator'; launched = $launched; display = (Calc-Display $root) }
  }
  # Notepad keeps the user's old tabs: write into a fresh tab, never over their document.
  # If a new tab does not actually open, stop: typing would land in one of their documents.
  if ($w.app -eq 'Notepad') {
    $AE0 = [Windows.Automation.AutomationElement]
    $tabCond = New-Object Windows.Automation.PropertyCondition($AE0::ControlTypeProperty, [Windows.Automation.ControlType]::TabItem)
    $tabsBefore = $root.FindAll([Windows.Automation.TreeScope]::Descendants, $tabCond).Count
    $opened = $false
    if ($tabsBefore -gt 0) {
      for ($try = 0; $try -lt 2 -and -not $opened; $try++) {
        $btn = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition($AE0::AutomationIdProperty, 'AddButton')))
        if (-not $btn) { $btn = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition($AE0::NameProperty, 'Add New Tab'))) }
        $pat = $null
        if ($btn -and $btn.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke() }
        else { [NeoInput]::Vk(0x11, $false, $false); [NeoInput]::Vk(0x4E, $false, $false); [NeoInput]::Vk(0x4E, $true, $false); [NeoInput]::Vk(0x11, $true, $false) }
        for ($i = 0; $i -lt 10 -and -not $opened; $i++) {
          Start-Sleep -Milliseconds 250
          $opened = ($root.FindAll([Windows.Automation.TreeScope]::Descendants, $tabCond).Count -gt $tabsBefore)
        }
      }
      if (-not $opened) { throw "I couldn't open a new Notepad tab, so I didn't type anything (your open documents are untouched)" }
    }
  }
  # Put the cursor in the text area (the first text box or document in the window).
  $AE = [Windows.Automation.AutomationElement]; $CT = [Windows.Automation.ControlType]
  $or = New-Object Windows.Automation.OrCondition(@(
    (New-Object Windows.Automation.PropertyCondition($AE::ControlTypeProperty, $CT::Edit)),
    (New-Object Windows.Automation.PropertyCondition($AE::ControlTypeProperty, $CT::Document))))
  $box = $null
  foreach ($e in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $or)) {
    if (-not $e.Current.IsOffscreen -and $e.Current.IsEnabled -and -not $e.Current.IsPassword) { $box = $e; break }
  }
  if ($box) { try { $box.SetFocus(); Start-Sleep -Milliseconds 200 } catch { } }
  $front = Check-Foreground-Safe
  $isShell = $shellApps -contains $app
  if ($isShell -and $req.submit -eq $true -and $text -match $dangerousShell) {
    throw "I won't run that in a shell (it looks destructive). I can type it without pressing Enter so you can check it first"
  }
  if ($isShell) { $text = $text -replace "`r?`n", ' & ' -replace '\s+&\s+$', '' }  # one line per command
  Check-Typing-Target
  $verified = Type-Verified $text $front.title
  $script:lastTyped = if ($req.submit -eq $true) { $null } else { @{ text = $text; h = $front.h } }
  if ($req.submit -eq $true) { [NeoInput]::Vk(0x0D, $false, $false); [NeoInput]::Vk(0x0D, $true, $false); $script:lastEdit = $null; Start-Sleep -Milliseconds 700 }
  $out = $null
  if ($isShell -and $req.submit -eq $true) { $out = Focused-Text; if ($out -and $out.Length -gt 600) { $out = $out.Substring($out.Length - 600) } }
  @{ typed = $text.Length; edit = $script:lastEdit; into = $front.title; app = $front.app; launched = $launched; new_tab = ($w.app -eq 'Notepad'); verified = $verified; output = $out }
}

# ---------------------------------------------------------------- radios (Wi-Fi, Bluetooth)
$script:winrtReady = $false
function Init-Radios {
  if ($script:winrtReady) { return }
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  [void][Windows.Devices.Radios.Radio, Windows.System.Devices, ContentType = WindowsRuntime]
  $script:asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  $script:winrtReady = $true
}
function Await-Op($op, $type) {
  $t = $script:asTaskGeneric.MakeGenericMethod($type).Invoke($null, @($op))
  if (-not $t.Wait(20000)) { throw 'Windows took too long to answer' }
  $t.Result
}
function Get-Radios {
  Init-Radios
  $acc = "" + (Await-Op ([Windows.Devices.Radios.Radio]::RequestAccessAsync()) ([Windows.Devices.Radios.RadioAccessStatus]))
  if ($acc -like 'Denied*') { throw "Windows won't let apps switch radios. Turn on Settings > Privacy & security > Radios for desktop apps" }
  @(Await-Op ([Windows.Devices.Radios.Radio]::GetRadiosAsync()) ([System.Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]]))
}
function Radio-Kind([string]$device) { if ($device -eq 'wifi') { 'WiFi' } elseif ($device -eq 'bluetooth') { 'Bluetooth' } else { throw "device must be wifi or bluetooth" } }
function Wifi-Ssid {
  try { $l = (netsh wlan show interfaces) | Where-Object { $_ -match '^\s*SSID\s*:' } | Select-Object -First 1; if ($l) { return ($l -replace '^\s*SSID\s*:\s*', '').Trim() } } catch { }
  $null
}
function Do-Radio($req) {
  $kind = Radio-Kind $req.device
  $found = @(Get-Radios | Where-Object { "$($_.Kind)" -eq $kind })
  if ($found.Count -eq 0) { throw ("this PC has no " + $(if ($kind -eq 'WiFi') { 'Wi-Fi adapter' } else { 'Bluetooth adapter' })) }
  $r = $found[0]; $before = "$($r.State)"
  if ($req.action -eq 'set') {
    $want = if ($req.state -eq 'on') { 'On' } else { 'Off' }
    if ($before -ne $want) {
      $res = "" + (Await-Op ($r.SetStateAsync($want)) ([Windows.Devices.Radios.RadioAccessStatus]))
      if ($res -ne 'Allowed') { throw ("Windows refused to turn " + $req.device + " " + $req.state + " (" + $res + "). Airplane mode or a hardware switch may be on") }
      for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Milliseconds 250
        $now = (Get-Radios | Where-Object { "$($_.Kind)" -eq $kind } | Select-Object -First 1)
        if ("$($now.State)" -eq $want) { break }
      }
    }
  }
  $after = "$((Get-Radios | Where-Object { "$($_.Kind)" -eq $kind } | Select-Object -First 1).State)"
  $ssid = $null; $connected = $null
  if ($kind -eq 'WiFi' -and $after -eq 'On') {
    Start-Sleep -Milliseconds 400
    $ssid = Wifi-Ssid   # needs Location access on recent Windows; usually null
    try { $ad = Get-NetAdapter -Physical -ErrorAction Stop | Where-Object { $_.PhysicalMediaType -like '*802.11*' } | Select-Object -First 1; if ($ad) { $connected = ($ad.Status -eq 'Up') } } catch { }
  }
  @{ device = $req.device; before = $before.ToLower(); state = $after.ToLower(); ssid = $ssid; connected = $connected }
}

function Do-Status {
  $cores = [Environment]::ProcessorCount
  $a = @{}; Get-Process | ForEach-Object { if ($_.CPU) { $a[$_.Id] = $_.CPU } }
  Start-Sleep -Milliseconds 700
  $busy = Get-Process | Where-Object { $a.ContainsKey($_.Id) -and $_.CPU } | ForEach-Object {
    [pscustomobject]@{ app = $_.ProcessName; cpu = [Math]::Round(($_.CPU - $a[$_.Id]) / 0.7 / $cores * 100, 1); mem_mb = [Math]::Round($_.WorkingSet64 / 1MB) } } |
    Group-Object app | ForEach-Object { [pscustomobject]@{ app = $_.Name; cpu = ($_.Group | Measure-Object cpu -Sum).Sum; mem_mb = ($_.Group | Measure-Object mem_mb -Sum).Sum } }
  $os = Get-CimInstance Win32_OperatingSystem
  $bat = Get-CimInstance Win32_Battery -ErrorAction SilentlyContinue | Select-Object -First 1
  @{ cpu_percent = [Math]::Round(($busy | Measure-Object cpu -Sum).Sum);
     memory_used_percent = [Math]::Round(100 - $os.FreePhysicalMemory / $os.TotalVisibleMemorySize * 100);
     memory_total_gb = [Math]::Round($os.TotalVisibleMemorySize / 1MB, 1);
     battery_percent = if ($bat) { $bat.EstimatedChargeRemaining } else { $null };
     plugged_in = if ($bat) { $bat.BatteryStatus -ne 1 } else { $true };
     top_cpu = @($busy | Sort-Object cpu -Descending | Select-Object -First 5 | ForEach-Object { @{ app = $_.app; cpu_percent = [Math]::Round($_.cpu, 1) } });
     top_memory = @($busy | Sort-Object mem_mb -Descending | Select-Object -First 5 | ForEach-Object { @{ app = $_.app; mb = $_.mem_mb } }) }
}

[Console]::Out.WriteLine('READY'); [Console]::Out.Flush()
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $req = $null; [NeoInput]::Hold = [IntPtr]::Zero
  try {
    $req = $line | ConvertFrom-Json
    $out = switch ($req.cmd) {
      'screen' { Do-Screen $req }
      'media' { Do-Media $req }
      'volume' { Do-Volume $req }
      'brightness' { Do-Brightness $req }
      'switch' { Do-Switch $req }
      'sound_output' { Do-SoundOutput $req }
      'recycle_bin' { Do-RecycleBin $req }
      'radio' { Do-Radio $req }
      'screen_find' { Do-ScreenFind $req }
      'screen_click' { Do-ScreenClick $req }
      'nav' { Do-Nav $req }
      'icon_names' { @{ names = @(Expand-Names ([string]$req.name)) } }
      'click_at' { Do-ClickAt $req }
      'window_shot' { Do-WindowShot $req }
      'window' { Do-Window $req }
      'input' { Do-Input $req }
      'app_type' { Do-AppType $req }
      'ui' { Do-Ui $req }
      'erase' { Do-Erase $req }
      'edit' { Do-Edit $req }
      'numbers' { Do-Numbers $req }
      'find_app' { Do-FindApp $req }
      'open_prep' { Do-OpenPrep $req }
      'open_wait' { Do-OpenWait $req }
      'locate' { Do-Locate $req }
      'arrange' { Do-Arrange $req }
      'clipboard_set' { Set-Clipboard -Value ([string]$req.text); @{ set = ([string]$req.text).Length } }
      'status' { Do-Status }
      'screenshot' { Do-Screenshot $req }
      'camera_capture' { Do-CameraCapture $req }
      'camera' { @{ devices = @(Get-PnpDevice -PresentOnly -Class Camera -ErrorAction SilentlyContinue | ForEach-Object { @{ name = $_.FriendlyName; status = $_.Status.ToString() } }) } }
      'clipboard' { $c = Get-Clipboard -Raw; @{ text = if ($c) { $c.Substring(0, [Math]::Min($c.Length, $max)) } else { '' } } }
      default { throw ('unknown command ' + $req.cmd) }
    }
    $out.ok = $true
  } catch {
    $out = @{ ok = $false; error = $_.Exception.Message }
  }
  if ($req) { $out.id = $req.id }  # lets Neo skip a late answer to a request it gave up on
  [Console]::Out.WriteLine(($out | ConvertTo-Json -Compress -Depth 5)); [Console]::Out.Flush()
}
