"""Live check of routines in the desktop app: made, edited, run, scheduled and deleted through the
Settings page. Uses a scratch data folder and harmless steps (nothing is locked, dimmed or paused).
Run from the project root with Neo closed. Argument: path of the neo-desktop.exe to test."""
import base64, datetime, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, time, urllib.request
import websocket

NW = 0x08000000
root = pathlib.Path.cwd(); exe = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target-cuda/debug/neo-desktop.exe").resolve())
if "neo-desktop.exe" in subprocess.run(["tasklist"], capture_output=True, text=True, creationflags=NW).stdout:
    sys.exit("Neo is open: quit it first")
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab")); data = tmp / "data"; (tmp / "Startup").mkdir(); data.mkdir()
(data / "settings.json").write_text('{"sounds": false, "chatter": "off", "actions_enabled": true}')
(data / "schedule.json").write_text(json.dumps([{"id": "lab", "kind": "reminder", "label": "take my lab notes", "due_ms": 1000}]))
with socket.socket() as k: k.bind(("127.0.0.1", 0)); port = k.getsockname()[1]
env = dict(os.environ, NEO_DATA_DIR=str(data), NEO_STARTUP_DIR=str(tmp / "Startup"), NO_COLOR="1", NEO_VOICE_DIR=str(pathlib.Path.home() / ".neo"), WEBVIEW2_USER_DATA_FOLDER=str(tmp / "web"),
           WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={port}")
log, shots, bad = tmp / "neo.log", root / "target/live", []; shots.mkdir(parents=True, exist_ok=True)


def check(label, ok, note=""):
    print("ok  " if ok else "FAIL", label, note, flush=True)
    if not ok: bad.append(label)


def until(fn, secs=10):
    end = time.time() + secs
    while True:
        try: v = fn()
        except Exception: v = None
        if v or time.time() > end: return v
        time.sleep(.1)


def call(method, **p):
    call.n += 1; ws.send(json.dumps({"id": call.n, "method": method, "params": p}))
    while True:
        r = json.loads(ws.recv())
        if r.get("id") == call.n: return r["result"]
call.n = 0


def js(code):
    r = call("Runtime.evaluate", expression=code, awaitPromise=True, returnByValue=True)
    if "exceptionDetails" in r: raise RuntimeError(r["exceptionDetails"])
    return r["result"].get("value")


text = lambda id: js(f"document.getElementById('{id}').innerText")
click = lambda sel: js(f"document.querySelector({json.dumps(sel)}).click()")
setv = lambda id, v: js(f"document.getElementById('{id}').value={json.dumps(v)}")
shot = lambda name: (shots / name).write_bytes(base64.b64decode(call("Page.captureScreenshot", format="png")["data"]))
saved = lambda: {r["name"]: r for r in json.loads((data / "routines.json").read_text(encoding="utf-8"))}
logged = lambda: log.read_text(encoding="utf-8", errors="replace")


def audit():
    f = data / "audit.jsonl"
    return [json.loads(l) for l in f.read_text(encoding="utf-8").splitlines()] if f.exists() else []


def button(card, label):  # a button on the card whose title is `card`
    js(f"[...document.querySelectorAll('#routines .card')].find(c=>c.innerText.startsWith({json.dumps(card)})).querySelectorAll('button')"
       f".forEach(b=>{{if(b.textContent==={json.dumps(label)})b.click()}})")


app = None
try:
    with open(log, "w") as f: app = subprocess.Popen([exe], env=env, stdout=f, stderr=f, creationflags=NW)
    t = until(lambda: next(t for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=1)) if t["type"] == "page"), 40)
    assert t, "the app's page never appeared"
    ws = websocket.create_connection(t["webSocketDebuggerUrl"], suppress_origin=True, timeout=20)
    assert until(lambda: js("!!window.__TAURI__ && document.readyState === 'complete'"), 20)
    assert until(lambda: "speech engines ready" in logged(), 90), "speech engines didn't start"
    check("the user's own voice, not a stand-in", 'tts="kokoro (bm_fable' in logged())
    check("a due reminder is spoken", bool(until(lambda: "Reminder: take your lab notes." in text("captions"), 20)))
    click("#settings-btn"); click("[data-tab=routines]")
    check("starts with good night and good morning", bool(until(lambda: "Good night" in text("routines") and "Good morning" in text("routines"))))
    # Mistakes are explained and nothing is saved.
    click("#r-new"); setv("r-name", "lab test"); setv("r-steps", "write me a poem"); click("#r-form [type=submit]")
    check("a step Neo can't do is refused", bool(until(lambda: "write me a poem" in text("r-error"))) and not (data / "routines.json").exists(), text("r-error"))
    setv("r-steps", "say Testing routines.\nwhat time is it\ncancel the reminder to feed the dragon\nset a timer for 10 minutes")
    js("(()=>{const q=document.getElementById('r-name');q.focus();q.dispatchEvent(new KeyboardEvent('keydown',{key:'m',bubbles:true}))})()")
    click("#r-form [type=submit]")
    check("saved and listed", bool(until(lambda: "Lab test" in text("routines"))) and list(saved()) == ["good night", "good morning", "lab test"])
    check("chosen tab is in view", js("(()=>{const r=document.querySelector('[data-tab=routines]').getBoundingClientRect();return r.left>=0&&r.right<=innerWidth})()"))
    shot("routines_list.png")
    # Run it: in order, past the failing step, and say what failed.
    button("Lab test", "Run")
    ran = until(lambda: len(audit()) >= 3 and audit(), 20) or audit()
    check("runs every step in order, past a failed one", [(a["tool"], a["ok"]) for a in ran] == [("time.now", True), ("reminder.cancel", False), ("timer.set", True)], str([(a["tool"], a["ok"]) for a in ran]))
    said = until(lambda: (lambda c: "One step didn't work" in c and c)(text("captions")), 10) or text("captions")
    check("says what didn't work", "One step didn't work" in said and "dragon" in said, repr(said[:200]))
    # Give it a time: the next minute (leave at least 15 s so it isn't already past).
    when = datetime.datetime.now() + datetime.timedelta(seconds=75); at = when.strftime("%H:%M")
    button("Lab test", "Edit"); until(lambda: text("r-title").startswith("Edit"))
    click("#r-auto"); setv("r-at", at); shot("routines_edit.png"); click("#r-form [type=submit]")
    check("schedule shown", bool(until(lambda: "every day at" in text("routines"))) and saved()["lab test"]["at"] == at)
    n = len(audit()); t0 = time.time()
    ok = until(lambda: len(audit()) >= n + 3, 110)
    check("runs by itself at its time, while asleep", bool(ok) and datetime.datetime.now().strftime("%H:%M") == at, f"at {datetime.datetime.now():%H:%M:%S}, set for {at}")
    # Actions off: nothing runs.
    js("window.__TAURI__.core.invoke('actions_set',{on:false})"); n = len(audit()); button("Lab test", "Run")
    check("actions off: refused", bool(until(lambda: "Actions are off" in text("captions"), 45)) and len(audit()) == n)
    # Delete takes two clicks.
    button("Lab test", "Delete"); check("one click doesn't delete", "lab test" in saved())
    button("Lab test", "Click again to delete"); check("deleted", bool(until(lambda: "lab test" not in saved() and "Lab test" not in text("routines"))))
    check("others untouched", list(saved()) == ["good night", "good morning"])
    time.sleep(6)  # one more look by the 5 s clock: it must not run a second time
    check("ran once only", logged().count("routine is due") == 1, str(logged().count("routine is due")))
    try: js("window.__TAURI__.core.invoke('quit_app')")
    except Exception: pass
    check("quits", bool(until(lambda: app.poll() is not None, 25)))
finally:
    if app and app.poll() is None: subprocess.run(["taskkill", "/PID", str(app.pid), "/F"], capture_output=True, creationflags=NW)
    if log.exists(): shutil.copy(log, shots / "app_routines.log")
    until(lambda: (shutil.rmtree(tmp, ignore_errors=True), not tmp.exists())[1])
print("failures:", len(bad), bad)
