"""Whole path: spoken sentence -> Whisper -> Neo -> a real (throwaway) app, checked by the app itself.

Step 1, what Whisper hears:  python eval/live/spoken.py say    then run the cargo line it prints
Step 2, act on it:           python eval/live/spoken.py act"""
import ctypes, json, os, pathlib, queue, re, shutil, subprocess, sys, tempfile, threading, time

root = pathlib.Path.cwd(); NW = 0x08000000; u32 = ctypes.windll.user32
say = root / "target/spoken.txt"
CASES = [  # (spoken, what must be true afterwards)
    ("Click on options.", lambda s, w: s["last"] == "tab Options"),
    ("Click the third checkbox.", lambda s, w: s["last"] == "Option 3 True"),
    ("Click on option twelve.", lambda s, w: s["last"] == "Option 12 True"),
    ("Click on the editor tab.", lambda s, w: s["last"] == "tab Editor"),
    ("Click on the title box.", lambda s, w: True),
    ("Erase everything.", lambda s, w: s["name"] == ""),
    ("Type annual report.", lambda s, w: s["name"].lower().strip(" .") == "annual report"),
    ("Replace report with summary.", lambda s, w: s["name"].lower().strip(" .") == "annual summary"),
    ("Erase the last word.", lambda s, w: s["name"].lower().strip(" .") == "annual"),
    ("Erase everything and type budget plan.", lambda s, w: s["name"].lower().strip(" .") == "budget plan"),
    ("Delete that.", lambda s, w: s["name"].strip(" .") == ""),
    ("Click apply to all.", lambda s, w: s["last"] == "button Apply to all"),
    ("Click on print.", lambda s, w: s["last"] == "button Print"),
    ("Click edit and then click preferences.", lambda s, w: s["last"] == "menu Preferences"),
    ("Click on folder three.", lambda s, w: s["last"] == "node Folder 3"),
    ("Click on records.", lambda s, w: s["last"] == "tab Records"),
    ("Click on item seven.", lambda s, w: s["last"] == "cell Item 7"),
    ("Show numbers.", lambda s, w: True),
    ("Hide the numbers.", lambda s, w: True),
    ("Maximise this window.", lambda s, w: w == "maximized"),
    ("Bring it back.", lambda s, w: w == "normal"),
    ("Minimise this.", lambda s, w: w == "minimized"),
    ("Bring it back.", lambda s, w: w == "normal"),
]
if sys.argv[1:] == ["say"]:
    say.write_text("\n".join(c[0] for c in CASES) + "\n", encoding="utf-8"); print(say); sys.exit()

heard = pathlib.Path(str(say) + ".heard").read_text(encoding="utf-8").splitlines()
assert len(heard) == len(CASES), f"{len(heard)} heard, {len(CASES)} cases"
tmp = pathlib.Path(tempfile.mkdtemp(prefix="neolab"))
src = (root / "eval/live/complex_apps.py").read_text(encoding="utf-8")
lab = re.search(r"LAB = r'''(.*?)'''", src, re.S).group(1)
st = tmp / "desk.json"; (tmp / "big.txt").write_text("A short document.", encoding="utf-8")
(tmp / "lab.ps1").write_text("\ufeff" + lab.replace("STATE", str(st)).replace("BIGFILE", str(tmp / "big.txt")), encoding="utf-8")
o = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True, creationflags=NW).stdout
skip = ",".join({l.split('","')[1] for l in o.splitlines() if l.count('","') > 2})
data = tmp / "data"; data.mkdir(); (data / "settings.json").write_text('{"actions_enabled": true, "permissions": {"control": "allow", "windows": "allow", "apps": "allow"}}')
app = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", str(tmp / "lab.ps1")], creationflags=NW)


def win():
    h = u32.FindWindowW(None, "NeoLab Desk")
    return h, "gone" if not h else "minimized" if u32.IsIconic(h) else "maximized" if u32.IsZoomed(h) else "normal"


def state():
    for _ in range(20):
        try: return json.loads(st.read_text(encoding="utf-8-sig"))
        except Exception: time.sleep(0.05)


end = time.time() + 20
while not (win()[0] and st.exists()) and time.time() < end: time.sleep(0.2)
neo = subprocess.Popen([str(root / "target-cuda/debug/neo.exe")], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, creationflags=NW,
                       env=dict(os.environ, NEO_DATA_DIR=str(data), NEO_SCREEN_SKIP=skip))
q = queue.Queue()
threading.Thread(target=lambda: [q.put(b) for b in iter(lambda: neo.stdout.read(1), b"")], daemon=True).start()


def reply(secs=60):
    buf, end = b"", time.time() + secs
    while time.time() < end and not buf.endswith("you › ".encode()):
        if buf.rstrip().endswith(b"[n]o >"): neo.stdin.write(b"n\n"); neo.stdin.flush(); buf += b" (asked)\n"
        try: buf += q.get(timeout=0.2)
        except queue.Empty: pass
    return buf.decode("utf-8", "replace").replace("you ›", "").strip()


bad = 0
try:
    reply()
    for (said, ok), text in zip(CASES, heard):
        t = time.time(); neo.stdin.write((text + "\n").encode()); neo.stdin.flush(); out = reply(); ms = int((time.time() - t) * 1000)
        good = False
        for _ in range(12):  # the app writes its state just after the action
            good = ok(state(), win()[1]) and "✗" not in out
            if good: break
            time.sleep(0.1)
        bad += not good
        print(f"{'ok  ' if good else 'FAIL'} {text:44} {ms:>5} ms" + ("" if good else f"  (said: {said})\n     {' | '.join(l.strip() for l in out.splitlines() if l.strip())[:500]}\n     {json.dumps({k: v for k, v in state().items() if k != 'big'})} {win()[1]}"), flush=True)
finally:
    neo.kill(); app.kill(); time.sleep(0.5); shutil.rmtree(tmp, ignore_errors=True)
print(f"{len(CASES) - bad}/{len(CASES)} passed")
