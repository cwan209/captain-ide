# Spike 3: same session alternating pty(TUI) -> headless -p --resume -> pty --resume -> headless again.
import sys, time, json, os, subprocess
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
PROJ = "/Users/lukewang/repos/captain-ide/.claude/worktrees/m0-spike-proj"
sid = json.load(open(f"{S}/logs/s2.meta.json"))["sid"]
def headless(prompt, extra=()):
    t = time.time()
    out = subprocess.run(["claude", "-p", "--resume", sid, "--model", "haiku", "--settings", f"{S}/run2.settings.json",
        "--output-format", "stream-json", "--verbose", *extra, prompt], cwd=PROJ, env=clean_env({"CAPTAIN_RUN_ID": "h"}),
        capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=120)
    ev = [json.loads(l) for l in out.stdout.splitlines() if l.strip().startswith("{")]
    init = next((e for e in ev if e.get("subtype") == "init"), {}); res = next((e for e in ev if e.get("type") == "result"), {})
    print(f"headless {time.time()-t:.1f}s rc={out.returncode} init.sid={init.get('session_id')} same={init.get('session_id')==sid} result={res.get('result')!r} cost={res.get('total_cost_usd')}")
    if out.returncode: print(out.stderr[-800:])
m = mark()
headless("What exact word did the peer session ask you to include earlier? Reply with just that word.")
print("  hooks:", [(h['tag'], h['in'].get('source')) for h in hooks(m) if h['tag'].startswith('cap:')])
# back to TUI
m = mark(); t0 = time.time()
p = Pty(["claude", "--resume", sid, "--model", "haiku", "--settings", f"{S}/run2.settings.json"], f"{S}/logs/s3.pty",
        env=clean_env({"CAPTAIN_RUN_ID": "r4"}), cwd=PROJ)
if p.wait_screen(r"Itrustthisfolder|I trust this folder", 8): print("TRUST DIALOG again"); p.keys(b"\x1b[B"); time.sleep(0.5); p.keys(b"\r")
h = wait_hook("cap:SessionStart", p, m, 30); print(f"tui resume SessionStart {time.time()-t0:.1f}s source={h and h['in'].get('source')} sid_same={h and h['in']['session_id']==sid}")
time.sleep(2); p.keys(b"How many user turns have there been in this conversation, roughly? Then say the word from my headless question. One line."); time.sleep(0.5); p.keys(b"\r")
h = wait_hook("cap:Stop", p, m, 60); print("tui Stop:", h and h["in"]["last_assistant_message"])
# headless while TUI still alive -> concurrent writer?
headless("Reply with just: CONCURRENT-OK")
p.keys(b"/exit"); time.sleep(0.3); p.keys(b"\r"); time.sleep(4); p.pump(1); print("tui alive after exit:", p.alive())
headless("Reply with just: AFTER-TUI")
