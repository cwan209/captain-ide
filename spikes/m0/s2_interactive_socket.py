# Spike 2: interactive TUI in a pty; hooks + statusLine via --settings; message socket delivery idle & busy.
import sys, time, uuid, json, os
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
PROJ = "/Users/lukewang/repos/captain-ide/.claude/worktrees/m0-spike-proj"
sid = str(uuid.uuid4()); sockp = f"{S}/socks/r3.sock"; os.makedirs(f"{S}/socks", mode=0o700, exist_ok=True)
open(HOOKLOG, "w").close(); open(f"{S}/logs/statusline.jsonl", "w").close()
argv = ["claude", "--session-id", sid, "--model", "haiku", "--settings", f"{S}/run2.settings.json",
        "--messaging-socket-path", sockp, "--allowedTools", "Bash(sleep *)", "Bash(echo *)"]
t0 = time.time(); p = Pty(argv, f"{S}/logs/s2.pty", env=clean_env({"CAPTAIN_RUN_ID": "r3"}), cwd=PROJ)
def T(): return f"{time.time()-t0:5.1f}s"
# trust dialog?
if p.wait_screen(r"Itrustthisfolder|I trust this folder", 15): print(T(), "TRUST DIALOG shown (default = No, exit)"); p.keys(b"\x1b[B"); time.sleep(0.3); p.keys(b"\r")
h = wait_hook("cap:SessionStart", p, timeout=30); print(T(), "SessionStart", bool(h), h and h["in"].get("session_id") == sid)
p.wait_screen(r"CAPSL", 20); print(T(), "statusline rendered:", "CAPSL" in p.text(20000))
print(T(), "socket exists:", os.path.exists(sockp), "registry:", [f for f in os.listdir(os.path.expanduser('~/.claude/sessions')) if f.startswith(str(p.pid))])
# A: message while idle
m = mark(); sock_send(sockp, "Reply with exactly: PONG-IDLE", session_id=sid)
h = wait_hook("cap:UserPromptSubmit", p, m, 30); print(T(), "idle msg -> UserPromptSubmit:", h and h["in"]["prompt"][:300])
h = wait_hook("cap:Stop", p, m, 60); print(T(), "idle msg -> Stop last:", h and h["in"]["last_assistant_message"])
# B: message while busy (tool running)
m = mark(); p.keys("Run `sleep 12` with Bash, then `echo done1` with Bash, then reply DONE".encode()); time.sleep(0.5); p.keys(b"\r")
h = wait_hook("cap:PreToolUse", p, m, 60); print(T(), "busy: PreToolUse", h and h["in"]["tool_input"])
sock_send(sockp, "ALSO: include the word BANANA in your final reply.", session_id=sid); print(T(), "sent busy msg")
h = wait_hook("cap:Stop", p, m, 120); print(T(), "busy -> Stop last:", h and h["in"]["last_assistant_message"])
for x in hooks(m): print("   ", x["ts"], x["tag"], (x["in"].get("prompt") or json.dumps(x["in"].get("tool_input") or ""))[:120])
time.sleep(3); p.pump(1)
m = mark(); h = wait_hook("cap:Stop", p, m, 20); print(T(), "extra Stop after busy?", h and h["in"]["last_assistant_message"])
# statusline payload
sl = [json.loads(l) for l in open(f"{S}/logs/statusline.jsonl") if l.strip()]
print("statusline calls:", len(sl)); print(json.dumps(sl[-1])[:1500] if sl else None)
json.dump({"sid": sid, "pid": p.pid}, open(f"{S}/logs/s2.meta.json", "w"))
# exit
p.keys(b"/exit"); time.sleep(0.3); p.keys(b"\r"); time.sleep(4); p.pump(1); print(T(), "alive after /exit:", p.alive())
h = [x for x in hooks() if x["tag"] == "cap:SessionEnd"]; print("SessionEnd:", h and h[-1]["in"].get("reason"))
print("socket after exit:", os.path.exists(sockp))
