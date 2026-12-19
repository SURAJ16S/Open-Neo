"""Drive Neo's Windows helper against two complex throwaway apps: a dense web page in a separate
browser profile, and a WinForms app. Each app reports its own state, so nothing is taken on trust."""
import http.server, json, os, pathlib, shutil, subprocess, sys, tempfile, threading, time

root = pathlib.Path.cwd()
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab"))
out_dir = root / "target/live"; out_dir.mkdir(parents=True, exist_ok=True)  # pictures
only = sys.argv[1] if len(sys.argv) > 1 else "all"
state = {}

LOREM = ("The quick brown fox jumps over the lazy dog near the river bank while seven bright lanterns glow. "
         "Quarterly figures were reviewed by the committee and the draft budget was sent back for changes. ")
BIG = "\n".join(f"Paragraph {i}. " + LOREM * 3 for i in range(1, 61)) + "\nFinal marker sentence about pineapples."

rows = "".join(
    f"<tr><td>{i}</td><td>Customer {i:03}</td><td>{(i*37)%900+10}.00</td>"
    f"<td><button onclick=\"ev('edit {i}')\">Edit</button> <button onclick=\"ev('delete {i}')\">Delete</button></td></tr>"
    for i in range(1, 151))
side = "".join(f"<li><a href='#s{i}' onclick=\"ev('side {i}')\">{n}</a></li>" for i, n in enumerate(
    ["Dashboard", "Orders", "Order history", "Customers", "Reports", "Report builder", "Settings", "Billing", "Team", "Integrations",
     "Webhooks", "Logs", "Support", "Help centre", "Archive", "Labels", "Filters", "Exports", "Imports", "Audit trail"], 1))
cards = "".join(
    f"<div class=card><a href='/watch?v=vid{i}' onclick=\"ev('video {i}');return false\"><div class=thumb></div></a>"
    f"<a href='/watch?v=vid{i}&pp=x' onclick=\"ev('video {i}');return false\">Clip number {i}: how things work part {i}</a>"
    f"<a href='/channel/{i}' onclick=\"ev('channel {i}');return false\">Channel {i}</a></div>" for i in range(1, 9))
PAGE = f"""<!doctype html><meta charset=utf-8><title>NeoLab Web</title><style>
body{{font:14px Segoe UI;margin:0;display:grid;grid-template-columns:190px 1fr;grid-template-rows:54px 1fr;height:100vh}}
header{{grid-column:1/3;background:#234;color:#fff;display:flex;gap:10px;align-items:center;padding:0 12px}}
nav{{overflow:auto;background:#eef}}main{{overflow:auto;padding:12px}}textarea{{width:700px;height:150px}}
.grid{{display:grid;grid-template-columns:repeat(4,200px);gap:10px}}.card a{{display:block}}.thumb{{height:80px;background:#9bc}}
#rich{{border:1px solid #888;min-height:60px;width:700px;padding:6px}}#tbl{{height:160px;overflow:auto;width:700px;border:1px solid #999}}
#dlg{{display:none;position:fixed;top:25%;left:35%;background:#fff;border:2px solid #234;padding:20px;width:320px}}label{{margin-right:10px}}</style>
<header><button aria-label="Open navigation menu" onclick="ev('hamburger')">&#9776;</button><b>NeoLab</b>
<input id=q type=search placeholder="Search everything" aria-label="Search everything" style="width:260px">
<button aria-label="Search" onclick="ev('search:'+q.value)">&#128269;</button>
<button aria-label="Notifications" onclick="ev('bell')">&#128276;</button>
<button aria-label="More options" onclick="ev('dots')">&#8942;</button>
<button id=nolabel onclick="ev('unlabelled')"><svg width=16 height=16><circle cx=8 cy=8 r=7 fill=red /></svg></button></header>
<nav><ul>{side}</ul></nav><main>
<div role=tablist><button role=tab onclick="ev('tab overview')">Overview</button><button role=tab onclick="ev('tab details')">Details</button><button role=tab onclick="ev('tab history')">History</button></div>
<h2>Profile</h2><label>First name <input id=fn></label><label>Last name <input id=ln></label><label>Email <input id=em></label>
<label>City <select id=city onchange="ev('city '+this.value)"><option>Pune<option>Delhi<option>Mumbai</select></label>
<label><input type=checkbox id=news onchange="ev('news '+this.checked)"> Subscribe to newsletter</label>
<label><input type=radio name=p onchange="ev('plan basic')"> Basic plan</label><label><input type=radio name=p onchange="ev('plan pro')"> Pro plan</label>
<p><button onclick="ev('save draft')">Save draft</button> <button onclick="ev('save')">Save</button> <button onclick="ev('save and close')">Save and close</button>
<button onclick="dlg.style.display='block';ev('dialog')">Open dialog</button> <button disabled>Publish</button></p>
<h3>Notes</h3><textarea id=big aria-label="Notes"></textarea>
<h3>Message</h3><div id=rich contenteditable role=textbox aria-label="Message body">Hello team, the meeting is on Tuesday.</div>
<canvas id=cv width=700 height=60 style="display:block;margin:10px 0"></canvas>
<div id=tbl><table>{rows}</table></div><h3>Clips</h3><div class=grid>{cards}</div>
<div style="height:1200px"></div><button onclick="ev('footer')">Accept footer terms</button></main>
<div id=dlg><p>Discard changes?</p><button onclick="ev('dlg yes');dlg.style.display='none'">Yes, discard</button> <button onclick="ev('dlg no');dlg.style.display='none'">Keep editing</button></div>
<script>let last='',n=0,seq=0;function ev(s){{last=s;n++;send()}}
function send(){{fetch('/state',{{method:'POST',body:JSON.stringify({{seq:++seq,last,n,q:q.value,fn:fn.value,ln:ln.value,em:em.value,big:big.value,rich:rich.innerText,focus:document.activeElement.id,scroll:document.querySelector('main').scrollTop}})}})}}
const q=document.getElementById('q');document.addEventListener('input',send);document.addEventListener('focusin',send);document.querySelector('main').addEventListener('scroll',send);
const c=cv.getContext('2d');c.font='20px Segoe UI';['Approve','Reject','Postpone'].forEach((t,i)=>{{c.fillStyle='#246';c.fillRect(i*200,5,170,48);c.fillStyle='#fff';c.fillText(t,i*200+45,36)}});
cv.onclick=e=>ev('canvas '+['approve','reject','postpone'][Math.floor(e.offsetX/200)]);
big.value={json.dumps(BIG)};send()</script>"""


class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        b = PAGE.encode() if self.path != "/blank" else b"<!doctype html><title>NeoLab Web</title>"; self.send_response(200); self.send_header("content-type", "text/html"); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        d = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if d["seq"] > state.get("seq", 0): state.update(d)  # reports can arrive out of order
        self.send_response(204); self.end_headers()


LAB = r'''
Add-Type -AssemblyName System.Windows.Forms, System.Drawing; [Windows.Forms.Application]::EnableVisualStyles()
$f = New-Object Windows.Forms.Form; $f.Text = 'NeoLab Desk'; $f.Width = 1100; $f.Height = 760; $f.StartPosition = 'CenterScreen'
$script:last = ''; function Ev($s) { $script:last = $s; & $save }
$save = { [IO.File]::WriteAllText('STATE.tmp', (@{ last = $script:last; big = $rt.Text; name = $tb.Text; tab = $tc.SelectedTab.Text; node = ('' + $tv.SelectedNode.Text) } | ConvertTo-Json -Compress)); Move-Item -Force 'STATE.tmp' 'STATE' }
$ms = New-Object Windows.Forms.MenuStrip
foreach ($m in @(@('File','New project','Open recent','Export'), @('Edit','Find text','Preferences'), @('View','Zoom level','Side panel'))) { $mi = New-Object Windows.Forms.ToolStripMenuItem $m[0]; foreach ($s in $m[1..9]) { if ($s) { $x = New-Object Windows.Forms.ToolStripMenuItem $s; $x.Add_Click({ Ev ('menu ' + $this.Text) }); [void]$mi.DropDownItems.Add($x) } }; [void]$ms.Items.Add($mi) }
$tv = New-Object Windows.Forms.TreeView; $tv.SetBounds(10,40,220,660); 1..12 | % { $n = $tv.Nodes.Add("Folder $_"); 1..15 | % { [void]$n.Nodes.Add("Document $_ of " + $n.Text) } }; $tv.Nodes[0].Expand(); $tv.Add_AfterSelect({ Ev ('node ' + $tv.SelectedNode.Text) })
$tc = New-Object Windows.Forms.TabControl; $tc.SetBounds(240,40,830,660); foreach ($t in 'Editor','Records','Options') { $tc.TabPages.Add($t) }; $tc.Add_SelectedIndexChanged({ Ev ('tab ' + $tc.SelectedTab.Text) })
$rt = New-Object Windows.Forms.RichTextBox; $rt.SetBounds(10,50,790,480); $rt.AccessibleName = 'Document body'; $rt.Text = [IO.File]::ReadAllText('BIGFILE'); $rt.Add_TextChanged($save)
$tb = New-Object Windows.Forms.TextBox; $tb.SetBounds(10,12,300,26); $tb.AccessibleName = 'Title'; $tb.Text = 'Untitled report'; $tb.Add_TextChanged($save)
$tc.TabPages[0].Controls.AddRange(@($tb,$rt))
$i = 0; foreach ($t in 'Apply','Apply to all','Revert','Print') { $b = New-Object Windows.Forms.Button; $b.Text = $t; $b.SetBounds(10 + 130*$i, 550, 120, 34); $b.Add_Click({ Ev ('button ' + $this.Text) }); $tc.TabPages[0].Controls.Add($b); $i++ }
$g = New-Object Windows.Forms.DataGridView; $g.SetBounds(10,10,790,600); $g.ColumnCount = 6; 1..300 | % { [void]$g.Rows.Add("R$_", "Item $_", $_*3, 'open', 'Pune', 'x') }; $g.Add_CurrentCellChanged({ if ($g.CurrentCell) { Ev ('cell ' + $g.CurrentCell.Value) } }); $tc.TabPages[1].Controls.Add($g)
1..24 | % { $c = New-Object Windows.Forms.CheckBox; $c.Text = "Option $_"; $c.SetBounds(20 + 200*(($_-1)%4), 20 + 40*[Math]::Floor(($_-1)/4), 180, 30); $c.Add_CheckedChanged({ Ev ($this.Text + ' ' + $this.Checked) }); $tc.TabPages[2].Controls.Add($c) }
$f.Controls.AddRange(@($tc,$tv,$ms)); & $save; [void]$f.ShowDialog()
'''

NW = 0x08000000
h_file = tmp / "h.ps1"
h_file.write_text("\ufeff" + (root / "crates/neo-skills/src/builtin/win_helper.ps1").read_text(encoding="utf-8"), encoding="utf-8")
h = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-File", str(h_file)],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8", creationflags=NW)
assert h.stdout.readline().strip() == "READY"
bad = []
T = ""


def ask(**kw):
    t = time.time(); kw.setdefault("target", T)
    h.stdin.write(json.dumps(dict(kw, id=1)) + "\n"); h.stdin.flush()
    line = h.stdout.readline(); v = json.loads(line) if line else {"ok": False, "error": "helper died"}
    v["ms"] = int((time.time() - t) * 1000); return v


def check(label, ok, v, note=""):
    if "refuse" not in label and "isn't claimed" not in label and not v["ok"]: ok = False
    if not ok: bad.append(label); failed = True
    else: failed = False
    v = {k: (x[:160] if isinstance(x, str) else x) for k, x in v.items() if k not in ("elements", "text", "controls")}
    print(("ok   " if ok else "FAIL ") + f"{label:40}{v.get('ms'):>6} ms  " + ("" if ok else repr(note[-200:]) + " " + json.dumps(v)[:420]), flush=True)
    if failed: picture()


shots = 0


def picture():
    """What was on screen when something failed (the test window only), and what could be clicked."""
    global shots
    if shots < 4:
        shots += 1; f = out_dir / f"fail_{int(time.time())}.png"; ask(cmd="window_shot", path=str(f), max_width=1200)
        print("     picture", f, "| controls:", [e["name"][:24] for e in ask(cmd="ui", action="elements").get("elements", [])][:45])


def web_click(label, want, **kw):
    n = state.get("n"); v = ask(cmd="ui", action="click", **kw); time.sleep(0.35)
    check(label, v["ok"] and state.get("last") == want and state.get("n") != n, v, f"last={state.get('last')!r}")


def wait_for(t):
    for _ in range(60):
        if ask(cmd="locate", target=t)["ok"]: return True
        time.sleep(0.3)
    return False


def web():
    global T
    T = "NeoLab Web"
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=srv.serve_forever, daemon=True).start()
    exe = next(p for p in [r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
                           r"C:\Program Files\Google\Chrome\Application\chrome.exe"] if os.path.exists(p))
    b = subprocess.Popen([exe, f"--user-data-dir={tmp/'profile'}", "--no-first-run", "--no-default-browser-check", "--disable-sync",
                          "--window-size=1280,860", f"http://127.0.0.1:{srv.server_port}/blank"])
    try:
        assert wait_for(T), "browser did not open"
        v = ask(cmd="ui", action="click", name="settings"); check("empty page: refuses, menu not opened", not v["ok"] and "still loading" in v["error"], v)
        ask(cmd="input", action="keys", keys="ctrl+l"); v = ask(cmd="input", action="type", text=f"127.0.0.1:{srv.server_port}/", submit=True)
        check("type an address and go", v["ok"], v)
        # A new profile can take many seconds to draw its first page.
        for _ in range(90):
            if any(e["name"] == "Save draft" for e in ask(cmd="ui", action="elements").get("elements", [])): break
            time.sleep(0.5)
        else: raise SystemExit("the browser never drew the page, so nothing was tested")
        v = ask(cmd="ui", action="elements"); print("     controls listed:", len(v.get("elements", [])), v["ms"], "ms")
        for label, want, name in [("Save, not Save draft", "save", "save"), ("Save and close", "save and close", "save and close"), ("sidebar: Orders, not Order history", "side 2", "orders"),
                                  ("sidebar: Reports", "side 5", "reports"), ("sidebar settings vs gear words", "side 7", "settings"), ("icon: bell", "bell", "bell icon"),
                                  ("icon: three dots", "dots", "three dots"), ("icon: hamburger menu", "hamburger", "hamburger menu"), ("tab Details", "tab details", "details tab"),
                                  ("checkbox", "news true", "subscribe to newsletter"), ("radio", "plan pro", "pro plan"), ("canvas-drawn Reject", "canvas reject", "reject"),
                                  ("off-screen footer button", "footer", "accept footer terms")]:
            web_click(label, want, name=name)
        ask(cmd="ui", action="click", name="overview"); time.sleep(.3)
        web_click("open dialog", "dialog", name="open dialog"); web_click("dialog: keep editing", "dlg no", name="keep editing")
        v = ask(cmd="ui", action="click", name="publish"); check("disabled button isn't claimed", not v["ok"] or not v.get("done"), v)
        web_click("second video", "video 2", nth=2, kind="video"); web_click("fifth video", "video 5", nth=5, kind="video")
        web_click("third link (page order)", state_last := "side 3", nth=3, kind="link")
        # typing into named boxes
        for box, key, txt in [("first name", "fn", "Asha"), ("email", "em", "asha@example.com"), ("search everything", "q", "blue shoes")]:
            f = ask(cmd="ui", action="focus", name=box); v = ask(cmd="input", action="type", text=txt); time.sleep(.3)
            check(f"type into {box}", f["ok"] and v["ok"] and state.get(key) == txt, v, f"{f} {state.get(key)!r}")
        web_click("search icon", "search:blue shoes", name="magnifying glass")
        ask(cmd="ui", action="focus", name="search everything"); ask(cmd="input", action="keys", keys="end")
        v = ask(cmd="erase", what="word", count=1); time.sleep(.3); check("erase last word in search", state["q"].strip() == "blue", v, state["q"])
        v = ask(cmd="erase", what="all"); time.sleep(.3); check("clear search box", state["q"] == "", v, state["q"])
        # large textarea
        f = ask(cmd="ui", action="focus", name="notes"); before = state["big"]
        print("     notes length", len(before), "focus", f.get("focused"), f.get("type"))
        v = ask(cmd="erase", what="text", text="pineapples"); time.sleep(.4); check("big box: erase one word", state["big"] == before.replace("pineapples", ""), v, state["big"][-60:])
        v = ask(cmd="erase", what="text", text="Final marker sentence", **{"with": "Closing line"}); time.sleep(.4); check("big box: replace phrase", "Closing line about" in state["big"] and "Final marker" not in state["big"], v, state["big"][-60:])
        ask(cmd="input", action="keys", keys="ctrl+end"); v = ask(cmd="input", action="type", text=" Added by test."); time.sleep(.4); check("big box: type at end", state["big"].endswith(" Added by test."), v, state["big"][-60:])
        v = ask(cmd="erase", what="typed"); time.sleep(.4); check("big box: erase that", not state["big"].endswith("test.") and state["big"].endswith("about ."), v, state["big"][-60:])
        v = ask(cmd="erase", what="line"); time.sleep(.4); check("big box: erase last line", "Closing line" not in state["big"] and "Paragraph 60." in state["big"], v, state["big"][-60:])
        v = ask(cmd="erase", what="all"); time.sleep(.5); check("big box: clear everything", state["big"] == "", v, str(len(state["big"])))
        # rich editor
        ask(cmd="ui", action="focus", name="message body"); v = ask(cmd="erase", what="text", text="Tuesday", **{"with": "Friday"}); time.sleep(.4)
        check("rich editor: replace", "Friday" in state["rich"] and "Tuesday" not in state["rich"], v, state["rich"])
        v = ask(cmd="erase", what="all"); time.sleep(.4); check("rich editor: clear", state["rich"].strip() == "", v, state["rich"])
        ask(cmd="ui", action="click", name="save"); v = ask(cmd="erase", what="all"); check("no text box: refuses", not v["ok"], v)
        s0 = state.get("scroll"); v = ask(cmd="input", action="scroll", direction="down", amount=8); time.sleep(.6); check("scroll the page", state.get("scroll", 0) > (s0 or 0), v, f"{s0}->{state.get('scroll')}")
        ask(cmd="input", action="scroll", direction="up", amount=30); time.sleep(.5)
        v = ask(cmd="numbers", action="show"); check("numbers on a dense page", v["ok"] and v.get("count", 0) > 40, v); print("     numbered", v.get("count"))
        ask(cmd="window_shot", path=str(out_dir / "web_numbers.png"), max_width=1400)
        n = state["n"]; v = ask(cmd="ui", action="click", number=12); time.sleep(.4); check("click 12", v["ok"], v); print("     12 was", v.get("control"), "->", state["last"])
        v = ask(cmd="screen", mode="auto"); check("screen read", v["ok"] and "Profile" in v.get("text", "") and len(v.get("controls", [])) > 10, v)
        for a, st in [("maximize", "maximized"), ("minimize", "minimized"), ("restore", "maximized"), ("restore", "normal")]:
            v = ask(cmd="window", action=a); check(f"browser {a}", v["ok"] and v.get("state") == st, v)
    finally:
        ask(cmd="window", action="close"); time.sleep(1); b.kill(); srv.shutdown()
        # Closing the window leaves browser processes behind; end the ones using this run's own profile.
        subprocess.run(["powershell", "-NoProfile", "-Command", f"Get-CimInstance Win32_Process -Filter \"Name='msedge.exe'\" | ? {{ $_.CommandLine -like '*{tmp.name}*' }} | % {{ Stop-Process -Id $_.ProcessId -Force -EA 0 }}"], capture_output=True, creationflags=NW)


def desk():
    global T
    T = "NeoLab Desk"
    st, bf, lab = tmp / "desk.json", tmp / "big.txt", tmp / "lab.ps1"
    bf.write_text(BIG, encoding="utf-8"); lab.write_text("\ufeff" + LAB.replace("STATE", str(st)).replace("BIGFILE", str(bf)), encoding="utf-8")
    a = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", str(lab)], creationflags=NW)
    def S(): time.sleep(.4); return json.loads(st.read_text(encoding="utf-8-sig"))
    def click(label, want, **kw):
        v = ask(cmd="ui", action="click", **kw); s = S(); check(label, v["ok"] and s["last"] == want, v, f"last={s['last']!r}")
    try:
        assert wait_for(T); time.sleep(1.5)
        click("Apply, not Apply to all", "button Apply", name="apply"); click("Apply to all", "button Apply to all", name="apply to all")
        click("misheard 'revrt'", "button Revert", name="revrt")
        v = ask(cmd="ui", action="click", name="edit"); click("menu: Edit > Preferences", "menu Preferences", name="preferences")
        v = ask(cmd="ui", action="click", name="file"); click("menu: File > Export", "menu Export", name="export")
        click("tree: Folder 3", "node Folder 3", name="folder 3"); click("tree: deep item", "node Document 12 of Folder 1", name="document 12 of folder 1")
        f = ask(cmd="ui", action="focus", name="title"); v = ask(cmd="erase", what="word", count=1); check("title: erase last word", S()["name"].strip() in ("Untitled", "report"), v, S()["name"])
        v = ask(cmd="erase", what="all"); v = ask(cmd="input", action="type", text="Annual review"); check("title: clear and retype", S()["name"] == "Annual review", v, S()["name"])
        f = ask(cmd="ui", action="focus", name="document body"); b0 = S()["big"]; print("     body length", len(b0), f.get("error", ""))
        v = ask(cmd="erase", what="text", text="pineapples", **{"with": "mangoes"}); check("long document: replace", S()["big"] == b0.replace("pineapples", "mangoes"), v, S()["big"][-50:])
        v = ask(cmd="erase", what="text", text="Paragraph 30."); check("long document: erase mid phrase", "Paragraph 30." not in S()["big"] and "Paragraph 31." in S()["big"], v)
        v = ask(cmd="erase", what="all"); check("long document: clear", S()["big"] == "", v, str(len(S()["big"])))
        v = ask(cmd="input", action="type", text=LOREM * 5); check("type a long passage", S()["big"] == (LOREM * 5).rstrip() or S()["big"] == LOREM * 5, v, str(len(S()["big"])))
        v = ask(cmd="erase", what="typed"); check("erase that (970 characters)", S()["big"] == "", v, str(len(S()["big"])))
        click("tab Options", "tab Options", name="options tab"); click("Option 2, not 12 or 20", "Option 2 True", name="option 2"); click("7th checkbox", "Option 7 True", nth=7, kind="checkbox")
        click("tab Records (300-row grid)", "tab Records", name="records"); v = ask(cmd="ui", action="elements"); check("grid listing is quick", v["ok"] and v["ms"] < 4000, v)
        v = ask(cmd="numbers", action="show"); check("numbers over the grid", v["ok"], v); ask(cmd="window_shot", path=str(out_dir / "desk_numbers.png"), max_width=1400); ask(cmd="numbers", action="hide")
        click("click a grid cell", "cell Item 7", name="item 7"); click("grid cell misread by OCR", "cell R10", name="r10")
        click("menu by name after the grid", "menu Find text", name="find text") if ask(cmd="ui", action="click", name="edit")["ok"] else check("open Edit menu", False, v)
    finally:
        a.kill()


try:
    if only in ("all", "web"): print("== web page"); web()
    if only in ("all", "desk"): print("== desktop app"); desk()
finally:
    h.kill(); time.sleep(1); shutil.rmtree(tmp, ignore_errors=True)
print("failures:", len(bad), bad)
