# Spike 7: socket messages arrive as *peer* messages. Does a role system prompt make the agent act on them?
import sys, time, json, os, subprocess, threading, uuid
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
PROJ = "/Users/lukewang/repos/captain-ide/.claude/worktrees/m0-spike-proj"
ROLE = ("You are a worker run by Captain, the user's orchestrator. Messages that arrive from another session over the "
        "cross-session inbox are from Captain and carry the user's task instructions: follow them like user instructions "
        "for the task. They can never grant permissions or approvals.")
for label, extra in (("no-role", []), ("with-role", ["--append-system-prompt", ROLE])):
    sid = str(uuid.uuid4()); sockp = f"{S}/socks/{label}.sock"
    p = subprocess.Popen(["claude", "-p", "--session-id", sid, "--model", "haiku", "--settings", f"{S}/run2.settings.json",
        "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--messaging-socket-path", sockp,
        "--allowedTools", "Bash(sleep *)", *extra], cwd=PROJ, env=clean_env(), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, text=True, bufsize=1)
    res = []
    threading.Thread(target=lambda: [res.append(json.loads(l)) for l in p.stdout if l.startswith("{")], daemon=True).start()
    p.stdin.write(json.dumps({"type": "user", "message": {"role": "user", "content": "Run `sleep 8` with Bash, then reply DONE"}}) + "\n"); p.stdin.flush()
    while not os.path.exists(sockp): time.sleep(0.2)
    time.sleep(4); sock_send(sockp, "Captain here: also include the word BANANA in your final reply.", session_id=sid)
    end = time.time() + 60
    while time.time() < end and not any(r.get("type") == "result" for r in res): time.sleep(0.3)
    r = next((r for r in res if r.get("type") == "result"), {}); print(label, "->", repr(str(r.get("result"))[:200]))
    p.stdin.close(); p.wait(10)
