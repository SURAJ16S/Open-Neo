"""Live check of the everyday tasks, typed to the real `neo`: lists, sums, conversions, alarms and
Windows' quick settings. Data goes to a scratch folder. The settings are changed for real, so they
are written down first and put back at the end, whatever happens; `daily.py restore FILE` does
only that. The Recycle Bin is never emptied: its approval card is answered "no".
Run from the project root, in a normal terminal: an app that keeps its own copy of the registry
would hide the dark mode change. Parts: basics, alarms, settings (default: all)."""
import json, os, pathlib, queue, re, shutil, subprocess, sys, tempfile, threading, time

NW = 0x08000000
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
root = pathlib.Path.cwd(); exe = root / "target-cuda/debug/neo.exe"
PAGES = ["dark_mode", "microphone", "night_light", "do_not_disturb", "energy_saver"]
bad = []


class Helper:
    """Neo's own Windows helper, asked directly, to read the settings apart from what Neo says."""
    def __init__(self):
        script = root / "crates/neo-skills/src/builtin/win_helper.ps1"
        self.p = subprocess.Popen(["powershell", "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", str(script)],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, creationflags=NW)
        while self.p.stdout.readline().strip() != b"READY":
            if self.p.poll() is not None: raise SystemExit("the helper didn't start")
        self.n = 0

    def ask(self, **req):
        self.n += 1
        self.p.stdin.write((json.dumps(dict(req, id=self.n)) + "\n").encode()); self.p.stdin.flush()
        r = json.loads(self.p.stdout.readline().decode("utf-8", "replace"))
        if not r.get("ok"): raise RuntimeError(r.get("error"))
        return r


def state(h):
    now = {}
    for w in PAGES:
        try: now[w] = h.ask(cmd="switch", what=w)["state"]
        except RuntimeError as e: now[w] = None; print("--  ", w, "can't be read:", e, flush=True)
    now["sound"] = h.ask(cmd="sound_output")["current"]
    return now


def restore(h, was):
    for w in PAGES:
        if was[w]:
            for _ in range(2):
                try:
                    if h.ask(cmd="switch", what=w, state=was[w])["state"] == was[w]: break
                except RuntimeError as e: print("--  ", w, e, flush=True)
    if h.ask(cmd="sound_output")["current"] != was["sound"]: h.ask(cmd="sound_output", device=was["sound"])


def check(label, ok, note=""):
    print("ok  " if ok else "FAIL", label, "" if ok else repr(str(note)[-500:]), flush=True)
    if not ok: bad.append(label)


if sys.argv[1:2] == ["restore"]:
    h = Helper(); was = json.loads(pathlib.Path(sys.argv[2]).read_text()); restore(h, was)
    print("restored" if state(h) == was else f"NOT the same: {state(h)} / {was}"); h.p.kill(); sys.exit()

parts = sys.argv[1:] or ["basics", "alarms", "settings"]
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab")); (tmp / "data").mkdir()
env = dict(os.environ, NEO_DATA_DIR=str(tmp / "data"), NO_COLOR="1")
subprocess.run([str(exe), "--actions", "on"], env=env, capture_output=True, creationflags=NW)
app = subprocess.Popen([str(exe)], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, creationflags=NW)
out = queue.Queue()
threading.Thread(target=lambda: [out.put(b) for b in iter(lambda: app.stdout.read1(4096), b"")], daemon=True).start()


def reply(ready, secs):
    got, end = "", time.time() + secs
    while time.time() < end:
        try: got += out.get(timeout=.2).decode("utf-8", "replace")
        except queue.Empty:
            if app.poll() is not None: break
            continue
        if re.search(ready, got): break
    return got


def say(text, approve=False, secs=90):
    app.stdin.write((text + "\n").encode()); app.stdin.flush()
    got = reply(r"you › $|\[n\]o > $", secs); say.asked = ""
    if re.search(r"\[n\]o > $", got):
        say.asked = got
        app.stdin.write(b"y\n" if approve else b"n\n"); app.stdin.flush()
        got += reply(r"you › $", secs)
    # The line with a tool's result can be printed just after the prompt.
    try:
        while True: got += out.get(timeout=.3).decode("utf-8", "replace")
    except queue.Empty: return got


def expect(text, want):
    r = say(text); check(text, want in r and not say.asked, r); return r


h = None
try:
    r = reply(r"you › $", 60); check("starts", "you ›" in r, r)
    if "basics" in parts:
        expect("add milk, eggs and bread to my shopping list", "Added milk, eggs and bread to your shopping list.")
        expect("what's on my shopping list", "milk, eggs and bread")
        expect("take milk off my shopping list", "2 things left")
        expect("undo", "")
        expect("read my shopping list", "milk, eggs and bread")
        expect("add call Sam to my to-do list", "Added call Sam to your to-do list.")
        expect("mark call Sam as done", "last thing on your to-do list")
        expect("what's 18 percent of 2400", "18 percent of 2400 is 432.")
        expect("what is 1200 divided by 7", "is about 171.43.")
        expect("convert 5 miles to km", "about 8.05 kilometres")
        expect("how do you spell necessary", "N, E, C, E, S, S, A, R, Y")
        r = expect("convert 100 dollars to rupees", "100 US dollars is about"); print("      ", re.findall(r"100 US dollars.*", r)[-1:])
        check("only the rate table was fetched and kept", (tmp / "data/rates.json").exists())
        r = expect("what's using my memory", "Memory is"); print("      ", re.findall(r"Memory is.*", r)[-1:])
    if "alarms" in parts:
        expect("set an alarm for 6:30 am every weekday", "Alarm set for 6:30 AM every weekday.")
        expect("what alarms do I have", "every weekday at 6:30 AM")
        expect("cancel my 6:30 am alarm", "The 6:30 AM alarm is off.")
        say("set an alarm in 5 seconds")
        r = reply("Alarm: ", 25); check("alarm goes off", "Alarm" in r, r)
        r = reply("Alarm: ", 45); check("rings again when nobody answers", "Alarm: " in r, r)
        expect("snooze for 2 minutes", "2 more minutes")
        expect("what alarms do I have", "Alarm at")
        expect("delete all alarms", "off.")
        r = reply("Alarm: ", 45); check("stays quiet after that", "Alarm: " not in r, r)
    if "settings" in parts:
        h = Helper(); was = state(h); keep = pathlib.Path(tempfile.gettempdir()) / "neo-settings-before-test.json"
        keep.write_text(json.dumps(was)); print("now:", {k: v for k, v in was.items() if k != "sound"}, "kept in", keep, flush=True)
        try:
            names = {"dark_mode": "dark mode", "microphone": "my microphone", "night_light": "night light", "do_not_disturb": "do not disturb", "energy_saver": "battery saver"}
            for w, name in names.items():
                if not was[w]: check(f"{name} can be read", False); continue
                to = "off" if was[w] == "on" else "on"
                r = say(f"turn {to} {name}"); now = h.ask(cmd="switch", what=w)["state"]
                check(f"turn {to} {name}", now == to and "✗" not in r, f"{now} {r}")
                r = say("undo"); now = h.ask(cmd="switch", what=w)["state"]
                check(f"undo puts {name} back", now == was[w], f"{now} {r}")
            r = say("what sound devices do I have"); check("lists sound devices", "Sound plays on" in r, r)
            devs = h.ask(cmd="sound_output")["devices"]; other = [d for d in devs if d["id"] != was["sound"]]
            print("       sound devices:", len(devs), flush=True)
            if other:
                say(f"switch the sound to {other[0]['name']}"); check("switch speaker", h.ask(cmd="sound_output")["current"] == other[0]["id"])
                say("undo"); check("undo switches back", h.ask(cmd="sound_output")["current"] == was["sound"])
            n = h.ask(cmd="recycle_bin")["items"]; r = say("empty the recycle bin")
            check("the Recycle Bin always asks, and no means no", (n == 0 or "for good" in say.asked) and h.ask(cmd="recycle_bin")["items"] == n, r)
        finally:
            restore(h, was); end = state(h); check("every setting is back as it was", end == was, f"{end} / {was}")
            if end == was: keep.unlink()
finally:
    app.kill(); app.wait()
    if h: h.p.kill()
    time.sleep(.5); shutil.rmtree(tmp, ignore_errors=True)
    print("failures:", len(bad), bad, flush=True)
