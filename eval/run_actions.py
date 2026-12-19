#!/usr/bin/env python3
"""Run eval/actions.toml against the real model in dry-run mode and score tool choice.

    python eval/run_actions.py [filter-substring] [--jobs N]
Needs: cargo build -p neo-cli, Ollama models installed. Dry-run: nothing is typed, clicked or changed.
"""
import os, re, subprocess, sys, tomllib, concurrent.futures as cf, pathlib

root = pathlib.Path(__file__).resolve().parent.parent
exe = root / "target-cuda" / "debug" / "neo.exe"
cases = tomllib.loads((root / "eval" / "actions.toml").read_text(encoding="utf-8"))["case"]
flt = next((a for a in sys.argv[1:] if not a.startswith("--")), "")
env = dict(os.environ)
env.setdefault("NEO_DATA_DIR", str(root / "target" / "eval-data"))
pathlib.Path(env["NEO_DATA_DIR"]).mkdir(parents=True, exist_ok=True)
tool_re = re.compile(r"▸\s+(\S+)\s*(.*)")

def run(c):
    try:
        out = subprocess.run([str(exe), "--dry-run", "--once", c["say"]], capture_output=True, text=True,
                             encoding="utf-8", errors="replace", timeout=240, env=env).stdout
    except subprocess.TimeoutExpired:
        return c, None, "", "timeout"
    m = tool_re.search(out)
    if not m:
        return c, None, "", out.strip().splitlines()[-1][:80] if out.strip() else "no output"
    return c, m.group(1), m.group(2), ""

todo = [c for c in cases if flt in c["say"]]
subprocess.run([str(exe), "--actions", "on"], env=env, capture_output=True)
fails = 0
with cf.ThreadPoolExecutor(max_workers=1) as ex:  # one at a time: the model is the bottleneck
    for c, tool, args, why in ex.map(run, todo):
        ok = (tool or "none") in c["tool"].split("|") and any(h in args.lower() for h in c.get("has", "").lower().split("|"))
        fails += not ok
        print(("PASS " if ok else "FAIL ") + c["say"] + ("" if ok else f"\n     wanted {c['tool']} {c.get('has','')!r}, got {tool} {args[:90]} {why}"))
print(f"\n{len(todo) - fails}/{len(todo)} passed")
sys.exit(1 if fails else 0)
