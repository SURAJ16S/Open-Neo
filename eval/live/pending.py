"""Live checks on throwaway windows: terminal erase, switching, minimise others, real websites.
Every program already running is hidden from Neo's helper, so only windows opened here can change."""
import ctypes, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, time, urllib.request

u32 = ctypes.windll.user32
NW = 0x08000000
root = pathlib.Path.cwd()
only = sys.argv[1] if len(sys.argv) > 1 else "all"
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab"))
bad, procs = [], []


def running():
    o = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True, creationflags=NW).stdout
    return {l.split('","')[1] for l in o.splitlines() if l.count('","') > 2}


def window(title):
    """(handle, state) of the first visible window whose title contains this."""
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def cb(h, _):
        b = ctypes.create_unicode_buffer(300); u32.GetWindowTextW(ctypes.c_void_p(h), b, 300)
        if title in b.value and u32.IsWindowVisible(ctypes.c_void_p(h)): found.append(h)
        return True
    u32.EnumWindows(cb, 0)
    if not found: return None, "gone"
    h = ctypes.c_void_p(found[0])
    return found[0], "minimized" if u32.IsIconic(h) else "maximized" if u32.IsZoomed(h) else "normal"


def until(f, secs=15):
    end = time.time() + secs
    while time.time() < end:
        v = f()
        if v: return v
        time.sleep(0.15)
    return None


os.environ["NEO_SCREEN_SKIP"] = ",".join(sorted(running()))
hf = tmp / "h.ps1"
hf.write_text("\ufeff" + (root / "crates/neo-skills/src/builtin/win_helper.ps1").read_text(encoding="utf-8"), encoding="utf-8")
H = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-File", str(hf)],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8", creationflags=NW)
assert H.stdout.readline().strip() == "READY"


def ask(**kw):
    t = time.time(); H.stdin.write(json.dumps(dict(kw, id=1)) + "\n"); H.stdin.flush()
    v = json.loads(H.stdout.readline() or '{"ok":false,"error":"helper died"}'); v["ms"] = int((time.time() - t) * 1000); return v


def check(label, ok, v, note=""):
    if not ok: bad.append(label)
    print(("ok   " if ok else "FAIL ") + f"{label:44}{v.get('ms', 0):>6} ms  " + ("" if ok else f"{note} {json.dumps(v)[:420]}"), flush=True)


def form(name, color):
    f = tmp / f"{name}.ps1"
    f.write_text(f"Add-Type -AssemblyName System.Windows.Forms;$f=New-Object Windows.Forms.Form;$f.Text='NeoLab {name}';$f.BackColor='{color}';$f.Width=500;$f.Height=320;[void]$f.ShowDialog()", encoding="utf-8")
    procs.append(subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", str(f)], creationflags=NW))
    assert until(lambda: window(f"NeoLab {name}")[0])


def terminal():
    procs.append(subprocess.Popen(["conhost.exe", "cmd.exe", "/k", "title NeoLab Console"], cwd=tmp))
    assert until(lambda: window("NeoLab Console")[0]); T = "NeoLab Console"; out = tmp / "said.txt"
    said = lambda: until(lambda: out.exists() and out.read_text().strip(), 4)
    ty = lambda t, **k: ask(cmd="input", action="type", text=t, target=T, **k)
    er = lambda w, n=1: ask(cmd="erase", what=w, count=n, target=T)
    ty("echo one two three"); v = er("word"); ty("four>said.txt", submit=True); check("terminal: erase last word, then run", said() == "one two four", v, repr(said())); out.unlink(missing_ok=True)
    ty("some wrong command"); v = er("line"); ty("echo clean>said.txt", submit=True); check("terminal: erase the line", said() == "clean", v, repr(said())); out.unlink(missing_ok=True)
    ty("oops this"); v = er("typed"); ty("echo again>said.txt", submit=True); check("terminal: erase that", said() == "again", v, repr(said())); out.unlink(missing_ok=True)
    ty("echo abcdef"); v = er("character", 3); ty(">said.txt", submit=True); check("terminal: erase 3 letters", said() == "abc", v, repr(said())); out.unlink(missing_ok=True)
    d = tmp / "empty_dir"; d.mkdir(); v = ty("rmdir /s /q empty_dir", submit=True); time.sleep(.5); check("terminal: destructive command not run", not v["ok"] and d.exists(), v)


def windows():
    form("Alpha", "LightBlue"); form("Beta", "LightPink")
    st = lambda n: window(f"NeoLab {n}")[1]; front = lambda n: u32.GetForegroundWindow() == window(f"NeoLab {n}")[0]
    ask(cmd="window", action="focus", target="NeoLab Alpha"); ask(cmd="window", action="focus", target="NeoLab Beta")
    v = ask(cmd="window", action="next"); check("switch window", v["ok"] and front("Alpha"), v)
    v = ask(cmd="window", action="next"); check("switch back", v["ok"] and front("Beta"), v)
    ask(cmd="window", action="maximize", target="NeoLab Beta")
    v = ask(cmd="window", action="minimize_others", target="NeoLab Alpha"); time.sleep(.4); check("minimise everything except", v["ok"] and st("Beta") == "minimized" and st("Alpha") == "normal" and front("Alpha"), v, st("Beta"))
    v = ask(cmd="window", action="restore_all"); time.sleep(.5); check("bring everything back (and still maximised)", v["ok"] and st("Beta") == "maximized", v, st("Beta"))
    a = ask(cmd="arrange", how="left", target="NeoLab Alpha"); ask(cmd="window", action="restore", target="NeoLab Beta"); v = ask(cmd="arrange", how="right", target="NeoLab Beta")
    l, r = ask(cmd="locate", target="NeoLab Alpha"), ask(cmd="locate", target="NeoLab Beta"); check("side by side", a["ok"] and v["ok"] and l["x"] < r["x"] and abs(l["y"] - r["y"]) < 20, v, f"{l} {r}")


def sites():
    """Real sites in a separate browser profile; the address comes from the browser's own debug port."""
    exe = next(p for p in [r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"] if os.path.exists(p))
    with socket.socket() as k: k.bind(("127.0.0.1", 0)); port = k.getsockname()[1]
    procs.append(subprocess.Popen([exe, f"--user-data-dir={tmp/'profile'}", "--no-first-run", "--no-default-browser-check", "--disable-sync", "--mute-audio",
                                   f"--remote-debugging-port={port}", "--window-size=1300,880", "https://en.wikipedia.org/wiki/Main_Page"]))
    def tab():
        try: return next(t for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=2)) if t["type"] == "page")
        except Exception: return {"url": "", "title": ""}
    def go(url):
        ask(cmd="input", action="keys", keys="ctrl+l", target="edge"); ask(cmd="input", action="type", text=url, target="edge", submit=True)
    T = "edge"
    until(lambda: "Wikipedia" in tab()["title"], 30); until(lambda: ask(cmd="locate", target=T)["ok"], 20); time.sleep(1.5); ask(cmd="ui", action="elements", target=T); time.sleep(1)
    f = ask(cmd="ui", action="focus", name="search wikipedia", target=T); v = ask(cmd="input", action="type", text="Alan Turing", target=T, submit=True)
    check("wikipedia: search box", bool(until(lambda: "Alan" in tab()["url"], 12)), v, tab()["url"] + str(f)); time.sleep(1.5)
    v = ask(cmd="ui", action="click", name="enigma machine", target=T); check("wikipedia: click a link in a long article", bool(until(lambda: "Enigma" in tab()["url"], 12)), v, tab()["url"]); time.sleep(1.5)
    v = ask(cmd="nav", direction="back", target=T); check("wikipedia: go back", bool(until(lambda: "Alan" in tab()["url"], 8)), v, tab()["url"]); time.sleep(1)
    v = ask(cmd="numbers", action="show", target=T); check("wikipedia: show numbers", v["ok"] and v["count"] > 30, v); ask(cmd="numbers", action="hide")
    go("youtube.com/results?search_query=lofi+music"); until(lambda: "lofi" in tab()["title"], 25); time.sleep(3)
    v = ask(cmd="ui", action="click", nth=2, kind="video", target=T); check("youtube: second video", bool(until(lambda: "/watch?v=" in tab()["url"] or len(tab()["url"].split("/shorts/")[-1]) == 11, 12)), v, tab()["url"]); print("     opened", v.get("control", "")[:80]); time.sleep(3)
    f = ask(cmd="ui", action="focus", name="search box", target=T); e = ask(cmd="erase", what="all", target=T); v = ask(cmd="input", action="type", text="rain sounds", target=T, submit=True)
    check("youtube: clear search and search again", bool(until(lambda: "rain" in tab()["url"], 12)), v, f"{tab()['url']} {f} {e}"); time.sleep(2)
    go("github.com/rust-lang/rust"); until(lambda: "rust" in tab()["title"].lower() and "github" in tab()["url"], 25); time.sleep(2.5)
    v = ask(cmd="ui", action="click", name="issues", target=T); check("github: Issues tab", bool(until(lambda: "/issues" in tab()["url"], 12)), v, tab()["url"])


try:
    for n, f in [("terminal", terminal), ("windows", windows), ("sites", sites)]:
        if only in ("all", n):
            print("==", n)
            try: f()
            except Exception as e: bad.append(n); print("FAIL", n, repr(e))
finally:
    if only in ("all", "sites"):  # the browser hands over to other processes; find them by this run's own profile folder
        subprocess.run(["powershell", "-NoProfile", "-Command", f"Get-CimInstance Win32_Process -Filter \"Name='msedge.exe'\" | ? {{ $_.CommandLine -like '*{tmp.name}*' }} | % {{ Stop-Process -Id $_.ProcessId -Force -EA 0 }}"], capture_output=True, creationflags=NW)
    H.kill()
    for p in procs: subprocess.run(["taskkill", "/pid", str(p.pid), "/t", "/f"], capture_output=True, creationflags=NW)
    time.sleep(1); shutil.rmtree(tmp, ignore_errors=True)
print("failures:", len(bad), bad)
