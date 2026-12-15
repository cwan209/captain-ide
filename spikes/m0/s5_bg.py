# Spike 5: claude --bg session: socket message, attach in a pty, stop, --bg --resume.
import sys, time, json, os, subprocess
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
PROJ = "/Users/lukewang/repos/captain-ide/.claude/worktrees/m0-spike-proj"
SID = "ac9af2b2-39d7-4d50-8967-b82f8d86620e"; SHORT = SID[:8]
def cc(*a, t=60): return subprocess.run(["claude", *a], cwd=PROJ, env=clean_env({"CAPTAIN_RUN_ID": "bg1"}), capture_output=True, text=True, timeout=t, stdin=subprocess.DEVNULL)
def agent():
    for x in json.loads(cc("agents", "--json", "--all").stdout or "[]"):
        if x.get("sessionId") == SID: return x
reg = json.load(open(os.path.expanduser(f"~/.claude/sessions/{agent()['pid']}.json")))
m = mark(); sock_send(reg["messagingSocketPath"], "Reply with just: BG-SOCKET", session_id=SID)
h = wait_hook("cap:Stop", None, m, 40); print("bg socket msg -> Stop:", h and h["in"]["last_assistant_message"])
# attach in a pty, type a message there, then detach with ctrl+z
m = mark(); p = Pty(["claude", "attach", SHORT], f"{S}/logs/s5attach.pty", env=clean_env(), cwd=PROJ)
print("attach shows transcript:", p.wait_screen(r"BG-SOCKET", 15))
p.keys(b"Reply with just: VIA-ATTACH"); time.sleep(0.5); p.keys(b"\r")
h = wait_hook("cap:Stop", p, m, 40); print("typed in attach -> Stop:", h and h["in"]["last_assistant_message"])
p.keys(b"\x1a"); time.sleep(2); p.pump(1); print("attach client alive after ctrl+z:", p.alive(), "| agent state:", (agent() or {}).get("state"))
p.kill()
# stop, then --bg --resume (same id?)
r = cc("stop", SHORT); print("stop:", r.returncode, r.stdout.strip()[-200:]); time.sleep(2); print("after stop:", agent())
m = mark(); r = cc("--bg", "--resume", SID, "--settings", f"{S}/run2.settings.json", "--model", "haiku", "--", "Reply with just: RESUMED-BG")
print("bg resume:", r.returncode, (r.stdout + r.stderr).strip()[:300])
h = wait_hook("cap:Stop", None, m, 60); print("bg resume Stop:", h and h["in"]["last_assistant_message"], "sid same:", h and h["in"]["session_id"] == SID)
print("agent now:", agent())
