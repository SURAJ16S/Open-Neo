"""Live check of the desktop app's "Start with Windows" and stop shortcut, through its own Settings
page. Uses a scratch data folder and a scratch Startup folder; the real ones are never touched.
Run from the project root with Neo closed. Argument: path of the neo-desktop.exe to test."""
import base64, ctypes, ctypes.wintypes as W, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, time, urllib.request
import websocket

root = pathlib.Path.cwd(); exe = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target-cuda/debug/neo-desktop.exe").resolve())
if "neo-desktop.exe" in subprocess.run(["tasklist"], capture_output=True, text=True, creationflags=0x08000000).stdout:
    sys.exit("Neo is open: quit it first")
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab")); data, start = tmp / "data", tmp / "Startup"; data.mkdir(); start.mkdir()
(data / "settings.json").write_text('{"sounds": false, "chatter": "off"}')
with socket.socket() as k: k.bind(("127.0.0.1", 0)); port = k.getsockname()[1]
env = dict(os.environ, NEO_DATA_DIR=str(data), NEO_STARTUP_DIR=str(start), NO_COLOR="1", NEO_VOICE_DIR=str(pathlib.Path.home() / ".neo"), WEBVIEW2_USER_DATA_FOLDER=str(tmp / "web"),
           WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={port}")
u = ctypes.WinDLL("user32"); log = tmp / "neo.log"; bad = []


def check(label, ok, note=""):
    print("ok  " if ok else "FAIL", label, note, flush=True)
    if not ok: bad.append(label)


def until(fn, secs=30):
    end = time.time() + secs
    while True:
        try: v = fn()
        except Exception: v = None
        if v or time.time() > end: return v
        time.sleep(.05)


def windows():
    """[(pid, visible)] for Neo's own window."""
    out = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, W.HWND, W.LPARAM)
    def cb(h, _):
        c, t = ctypes.create_unicode_buffer(99), ctypes.create_unicode_buffer(99); u.GetClassNameW(W.HWND(h), c, 99); u.GetWindowTextW(W.HWND(h), t, 99)
        if c.value == "Tauri Window" and t.value == "Neo":
            p = W.DWORD(); u.GetWindowThreadProcessId(W.HWND(h), ctypes.byref(p)); out.append((p.value, bool(u.IsWindowVisible(W.HWND(h)))))
        return True
    u.EnumWindows(cb, 0); return out


class Page:
    def __init__(self):
        t = until(lambda: next(t for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=1)) if t["type"] == "page"), 40)
        assert t, "the app's page never appeared"
        self.ws = websocket.create_connection(t["webSocketDebuggerUrl"], suppress_origin=True, timeout=20); self.n = 0
        assert until(lambda: self.js("!!window.__TAURI__ && document.readyState === 'complete'"), 20)
    def call(self, method, **p):
        self.n += 1; self.ws.send(json.dumps({"id": self.n, "method": method, "params": p}))
        while True:
            r = json.loads(self.ws.recv())
            if r.get("id") == self.n: return r["result"]
    def js(self, code):
        r = self.call("Runtime.evaluate", expression=code, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in r: raise RuntimeError(r["exceptionDetails"])
        return r["result"].get("value")
    def settings(self): return self.js("window.__TAURI__.core.invoke('settings_get')")
    def pick(self, id, value):
        self.js(f"(()=>{{const e=document.getElementById('{id}');e.value='{value}';e.dispatchEvent(new Event('change'))}})()")
    def quit(self):
        try: self.js("window.__TAURI__.core.invoke('quit_app')")
        except Exception: pass
        self.ws.close(); return until(lambda: not windows(), 25)


def press():
    for vk, up in ((0x11, 0), (0x12, 0), (0x51, 0), (0x51, 2), (0x12, 2), (0x11, 2)): u.keybd_event(vk, 0, up, 0)


try:
    with open(log, "w") as f: subprocess.Popen([exe], env=env, stdout=f, stderr=f, creationflags=0x08000000)
    text = lambda: log.read_text(encoding="utf-8", errors="replace")
    check("normal start shows the window", bool(until(lambda: any(v for _, v in windows()), 40)))
    check("shortcut registered at start", bool(until(lambda: "ctrl+alt+q" in text(), 10)) and 'error="none"' in text())
    # Press it while Neo says its greeting.
    if until(lambda: "speech engines ready" in text(), 90):
        def cut():
            press(); time.sleep(.1); return "barge-in" in text()
        check("shortcut cuts Neo off while it speaks", bool(until(cut, 8)))
    else: check("speech engines started", False, text()[-600:])
    p = Page(); s = p.settings()
    check("off by default, shortcut Ctrl+Alt+Q", s["autostart"] is False and s["stop_key"] == "ctrl+alt+q" and not s["stop_key_error"], "")
    p.js("document.getElementById('settings-btn').click();document.querySelector('[data-tab=app]').click()")
    until(lambda: p.js("document.getElementById('s-stopkey').options.length === 5"), 10)
    out = root / "target/live"; out.mkdir(parents=True, exist_ok=True)
    (out / "app_settings.png").write_bytes(base64.b64decode(p.call("Page.captureScreenshot", format="png")["data"]))
    p.js("document.getElementById('s-auto').click()")
    cmd = start / "Neo.cmd"
    check("switch on writes one startup file", bool(until(cmd.exists, 5)) and len(list(start.iterdir())) == 1 and until(lambda: p.settings()["autostart"], 5))
    # A shortcut someone else owns: say so, keep the old one, save nothing.
    assert u.RegisterHotKey(None, 7, 0, 0x13); p.pick("s-stopkey", "pause")
    msg = until(lambda: (lambda m: "another app" in m and m)(p.js("document.getElementById('settings-msg').textContent")), 5)
    check("taken shortcut is refused", bool(msg) and until(lambda: p.js("document.getElementById('s-stopkey').value") == "ctrl+alt+q", 5) and p.settings()["stop_key"] == "ctrl+alt+q", msg or "")
    n = text().count("INFO neo_desktop: stop shortcut\n"); press()
    check("old shortcut still works after that", bool(until(lambda: text().count("INFO neo_desktop: stop shortcut\n") > n, 3)))
    u.UnregisterHotKey(None, 7); p.pick("s-stopkey", "pause")
    check("free shortcut is saved at once", bool(until(lambda: json.loads((data / "settings.json").read_text()).get("stop_key") == "pause", 5)))
    check("settings file keeps the rest", json.loads((data / "settings.json").read_text())["chatter"] == "off")
    check("quits", bool(p.quit()))
    # What Windows does at sign-in: run the file.
    subprocess.Popen(["cmd", "/c", str(cmd)], env=env, creationflags=0x08000000)
    check("the startup file starts Neo", bool(until(windows, 60)), str(windows())); p = Page()
    check("...hidden in the tray", not any(v for _, v in windows()), str(windows()))
    check("...with the saved shortcut", p.settings()["stop_key"] == "pause" and not p.settings()["stop_key_error"])
    first = windows()[0][0]
    a = subprocess.Popen([exe, "--startup"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=0x08000000); a.wait(60)
    check("a second sign-in start stays hidden", [w for w in windows()] == [(first, False)], str(windows()))
    a = subprocess.Popen([exe], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=0x08000000); a.wait(60)
    check("opening Neo yourself shows it", bool(until(lambda: windows() == [(first, True)], 10)), str(windows()))
    p.js("document.getElementById('settings-btn').click()"); until(lambda: p.js("document.getElementById('s-auto').checked"), 10)
    p.js("document.getElementById('s-auto').click()")
    check("switch off removes the file", bool(until(lambda: not cmd.exists(), 5)))
    check("quits again", bool(p.quit()))
finally:
    for pid, _ in windows(): subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True, creationflags=0x08000000)
    shutil.copy(log, root / "target/live/app_startup.log") if log.exists() else None
    until(lambda: (shutil.rmtree(tmp, ignore_errors=True), not tmp.exists())[1], 10)
print("failures:", len(bad), bad)
