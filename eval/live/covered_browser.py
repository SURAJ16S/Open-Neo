"""A browser that opens behind a maximized window stops drawing. When Neo brings it forward, the page
must start drawing again. Runs Neo's helper with and without its window refresh.
Opens its own cover window and its own Edge profile; takes the front of the screen while it runs."""
import ctypes, ctypes.wintypes as W, http.server, json, os, pathlib, shutil, subprocess, sys, tempfile, threading, time

ROUNDS = int(sys.argv[1]) if len(sys.argv) > 1 else 8
NW = 0x08000000
u = ctypes.WinDLL("user32")
u.FindWindowW.restype = W.HWND; u.FindWindowW.argtypes = [W.LPCWSTR, W.LPCWSTR]
u.SetWindowPos.argtypes = [W.HWND, W.HWND] + [ctypes.c_int] * 4 + [W.UINT]
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab"))
src = (pathlib.Path.cwd() / "crates/neo-skills/src/builtin/win_helper.ps1").read_text(encoding="utf-8")
CALL = "SetPos(h, IntPtr.Zero, 0, 0, 0, 0, 0x4037);"
assert src.count(CALL) == 1
VARIANTS = {"with refresh": src, "without": src.replace(CALL, "")}
edge = next(p for p in (os.path.expandvars(r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe"),
                        os.path.expandvars(r"%ProgramFiles%\Microsoft\Edge\Application\msedge.exe")) if os.path.exists(p))
state = {}
PAGE = b"""<!doctype html><title>NeoLab Web</title><script>let f=0,run=location.hash;
function tick(){f++;requestAnimationFrame(tick)}requestAnimationFrame(tick);
setInterval(()=>fetch('/state',{method:'POST',body:JSON.stringify({run,frames:f,vis:document.visibilityState})}),100)</script>"""


class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        self.send_response(200); self.send_header("content-type", "text/html"); self.end_headers(); self.wfile.write(PAGE)
    def do_POST(self):
        d = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if d["run"] == state.get("run"): state.update(d)  # ignore the previous browser's last reports
        self.send_response(204); self.end_headers()


srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=srv.serve_forever, daemon=True).start()


def wait(fn, secs):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v: return v
        time.sleep(.05)


def helper(text, i):
    f = tmp / f"h{i}.ps1"; f.write_text("\ufeff" + text, encoding="utf-8")
    p = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-File", str(f)],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8", creationflags=NW)
    assert p.stdout.readline().strip() == "READY"; return p


def ask(p, **kw):
    p.stdin.write(json.dumps(dict(kw, id=1)) + "\n"); p.stdin.flush(); return json.loads(p.stdout.readline())


def end_edge(mark):
    subprocess.run(["powershell", "-NoProfile", "-Command", f"Get-CimInstance Win32_Process -Filter \"Name='msedge.exe'\" | ? {{ $_.CommandLine -like '*{mark}*' }} | % {{ Stop-Process -Id $_.ProcessId -Force -EA 0 }}"], capture_output=True, creationflags=NW)


cover = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-WindowStyle", "Hidden", "-Command",
    "Add-Type -AssemblyName System.Windows.Forms; $f=New-Object Windows.Forms.Form; $f.Text='NeoLab Other'; $f.WindowState='Maximized'; [void]$f.ShowDialog()"], creationflags=NW)
helpers, tally = {}, {k: {"drew": 0, "blank": 0, "not raised": 0, "not covered": 0} for k in VARIANTS}
try:
    ch = wait(lambda: u.FindWindowW(None, "NeoLab Other"), 15); assert ch, "cover window didn't open"
    helpers = {k: helper(v, i) for i, (k, v) in enumerate(VARIANTS.items())}
    for n in range(ROUNDS):
        for name, p in helpers.items():
            run = f"#r{time.time_ns()}"; state.clear(); state["run"] = run; prof = tmp / f"p{run[2:]}"
            u.SetWindowPos(ch, -1, 0, 0, 0, 0, 0x13)  # stays on top while the browser starts
            size = ["--start-maximized"] if n % 2 else ["--window-size=1280,860"]
            subprocess.Popen([edge, f"--user-data-dir={prof}", "--no-first-run", "--no-default-browser-check", "--disable-sync", *size, f"http://127.0.0.1:{srv.server_port}/{run}"])
            covered = wait(lambda: state.get("vis") == "hidden", 8)
            u.SetWindowPos(ch, -2, 0, 0, 0, 0, 0x13)
            r = ask(p, cmd="window", action="focus", target="NeoLab Web"); t = time.time(); f0 = state.get("frames", 0)
            drew = wait(lambda: state.get("vis") == "visible" and state.get("frames", 0) > f0 + 5, 5)
            result = "not covered" if not covered else "not raised" if not r["ok"] else "drew" if drew else "blank"
            tally[name][result] += 1
            print(f"{name:13} {result:11} {time.time()-t:.1f}s {r.get('error', '')[:140]}", flush=True)
            end_edge(prof.name)
finally:
    for p in helpers.values(): p.kill()
    cover.kill(); end_edge(tmp.name); srv.shutdown(); time.sleep(1); shutil.rmtree(tmp, ignore_errors=True)
for k, v in tally.items(): print(k, v)
