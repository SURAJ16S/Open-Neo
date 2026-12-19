"""Drive the Windows helper against a throwaway window this script creates and closes."""
import json, pathlib, subprocess, sys, tempfile, time

root = pathlib.Path.cwd()
helper = root / "crates/neo-skills/src/builtin/win_helper.ps1"
tmp = pathlib.Path(tempfile.mkdtemp())
h_file = tmp / "h.ps1"
h_file.write_text("\ufeff" + helper.read_text(encoding="utf-8"), encoding="utf-8")
lab = tmp / "lab.ps1"
lab.write_text(r'''
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form; $f.Text = 'NeoLab Window'; $f.Width = 700; $f.Height = 480; $f.StartPosition = 'CenterScreen'
$t = New-Object Windows.Forms.TextBox; $t.Multiline = $true; $t.SetBounds(20,20,640,120); $t.AccessibleName = 'Notes'; $f.Controls.Add($t)
$l = New-Object Windows.Forms.Label; $l.SetBounds(20,150,640,24); $l.Text = 'last: none'; $f.Controls.Add($l)
$i = 0; foreach ($n in 'Save as copy','Save','Cancel','Magnify','Delete') { $b = New-Object Windows.Forms.Button; $b.Text = $n; $b.SetBounds(20 + 125*$i, 190, 115, 36); $b.Add_Click({ $l.Text = 'last: ' + $this.Text; $f.Text = 'NeoLab Window - ' + $this.Text }); $f.Controls.Add($b); $i++ }
$w = { [IO.File]::WriteAllText('STATE', '[' + $t.Text + ']' + [char]1 + $f.Text) }; $t.Add_TextChanged($w); $f.Add_TextChanged($w); & $w
$f.Add_Shown({ $t.Focus() }); [void]$f.ShowDialog()
'''.replace('STATE', str(tmp / 'state.txt')), encoding="utf-8")
app = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", str(lab)],
                       creationflags=0x08000000)
h = subprocess.Popen(["powershell", "-NoProfile", "-Sta", "-ExecutionPolicy", "Bypass", "-File", str(h_file)],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8", creationflags=0x08000000)
assert h.stdout.readline().strip() == "READY"
T = "NeoLab"
bad = 0


def ask(**kw):
    t = time.time()
    h.stdin.write(json.dumps(dict(kw, id=1)) + "\n"); h.stdin.flush()
    v = json.loads(h.stdout.readline())
    v["ms"] = int((time.time() - t) * 1000)
    return v


def check(label, ok, v):
    global bad
    bad += not ok
    print(("ok   " if ok else "FAIL ") + f"{label:34} {v.get('ms')} ms  " + ("" if ok else json.dumps(v)[:400]))


def text():
    v = ask(cmd="ui", action="elements", target=T)
    r = ask(cmd="screen", mode="auto")
    return r


def box():
    """The text box content, read through a fresh helper-independent route."""
    time.sleep(0.15)
    return (tmp / "state.txt").read_text(encoding="utf-8-sig").split("\x01")


def expect(label, want, **kw):
    v = ask(**kw)
    b = box()
    check(label, v["ok"] and b and b[0] == f"[{want}]", dict(v, box=b))


try:
    for _ in range(40):
        if ask(cmd="locate", target=T)["ok"]:
            break
        time.sleep(0.25)
    time.sleep(0.5)
    er = dict(cmd="erase", target=T)
    expect("type", "one two three four", cmd="input", action="type", text="one two three four", target=T)
    expect("erase last word", "one two three ", what="word", count=1, **er)
    expect("erase 2 words", "one ", what="word", count=2, **er)
    expect("type more", "one cat and cat", cmd="input", action="type", text="cat and cat", target=T)
    expect("replace last cat", "one cat and dog", what="text", text="cat", **{"with": "dog"}, **er)
    expect("erase the word and", "one cat  dog", what="text", text="and", **er)
    ask(cmd="input", action="keys", keys="ctrl+end", target=T)
    expect("type hello", "one cat  dog hello", cmd="input", action="type", text=" hello", target=T)
    expect("erase that (typed)", "one cat  dog", what="typed", **er)
    expect("erase 2 letters", "one cat  d", what="character", count=2, **er)
    v = ask(what="text", text="zebra", **er); check("missing word is refused", not v["ok"] and "can't find" in v["error"], v)
    expect("erase line", "", what="line", **er)
    ask(cmd="input", action="type", text="abc def", target=T)
    expect("erase all", "", what="all", **er)

    v = ask(cmd="ui", action="click", name="save", target=T); time.sleep(0.2)
    check("click save (not 'save as')", v["ok"] and box()[-1].endswith("- Save"), v)
    v = ask(what="all", **er); check("erase refused on a button" if not v["ok"] else "erase after click", True, v); print("       ", v.get("error"))
    v = ask(cmd="ui", action="click", name="save as copy button", target=T); check("click save as copy", v["ok"] and box()[-1].endswith("Save as copy"), v)
    v = ask(cmd="ui", action="click", name="cancl", target=T); check("misheard 'cancl'", v["ok"] and box()[-1].endswith("Cancel"), v)
    v = ask(cmd="ui", action="click", nth=4, kind="button", target=T); b = box(); check("4th button", v["ok"] and b[-1].endswith("Magnify"), dict(v, box=b))
    v = ask(cmd="numbers", action="show", target=T); check("show numbers", v["ok"] and v.get("count", 0) >= 6, v); print("        numbered", v.get("count"))
    if len(sys.argv) > 1:
        ask(cmd="window_shot", path=sys.argv[1], max_width=0, target=T)
    v = ask(cmd="ui", action="click", number=3, target=None); b = box(); check("click a number", v["ok"], dict(v, box=b)); print("        pressed", v.get("control"), b[-1:])
    v = ask(cmd="ui", action="click", name="no such thing", target=T); check("unknown control is refused", not v["ok"], v)

    for a, st in [("maximize", "maximized"), ("restore", "normal"), ("minimize", "minimized"), ("restore", "normal")]:
        v = ask(cmd="window", action=a, **({} if (a, st) == ("restore", "normal") and v.get("state") == "minimized" else {"target": T}))
        loc = ask(cmd="locate", target=T)
        check(a, v["ok"] and loc.get("state") == st and "NeoLab" in v.get("title", ""), dict(v, loc=loc))
    ask(cmd="window", action="maximize", target=T); v = ask(cmd="window", action="maximize", target=T); check("already maximized", v.get("already") is True, v)
    ask(cmd="window", action="restore", target=T)
    v = ask(cmd="arrange", how="left", target=T); loc = ask(cmd="locate", target=T); check("snap left", v["ok"] and loc["x"] <= 10, dict(v, loc=loc))
    ask(cmd="window", action="focus", target=T)
    v = ask(cmd="screen", mode="auto"); check("screen: controls listed", v["ok"] and any("Magnify" in c for c in v.get("controls", [])), v)
    print("        ", {k: v.get(k) for k in ("title", "cursor_in", "controls")})
    if not ask(cmd="locate", target="calculator")["ok"]:
        p = ask(cmd="open_prep", name="Calculator", new=False); subprocess.Popen(["explorer.exe", "calculator:"])
        v = ask(cmd="open_wait", name="Calculator"); check("open and wait for window", v.get("seen") and "Calc" in v.get("title", ""), v)
        v = ask(cmd="window", action="maximize", target="calculator"); check("maximize a store app", v["ok"], v)
        v = ask(cmd="open_prep", name="Calculator", new=False); check("second open brings it forward", v.get("open") is True, v)
        ask(cmd="window", action="close", target="calculator")
finally:
    h.kill(); app.kill()
print("failures:", bad)
