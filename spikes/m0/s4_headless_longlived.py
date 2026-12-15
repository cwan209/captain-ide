# Spike 4: long-lived headless `claude -p --input-format stream-json --output-format stream-json`.
# Multiple turns over stdin, a message while busy, socket injection, interrupt control request, cost per turn.
import sys, time, json, os, subprocess, threading, uuid
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
PROJ = "/Users/lukewang/repos/captain-ide/.claude/worktrees/m0-spike-proj"
sid = str(uuid.uuid4()); sockp = f"{S}/socks/h1.sock"
p = subprocess.Popen(["claude", "-p", "--session-id", sid, "--model", "haiku", "--settings", f"{S}/run2.settings.json",
    "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--messaging-socket-path", sockp,
    "--allowedTools", "Bash(sleep *)", "Bash(echo *)"],
    cwd=PROJ, env=clean_env({"CAPTAIN_RUN_ID": "h1"}), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
t0 = time.time(); ev = []; lock = threading.Lock()
def rd():
    for l in p.stdout:
        try: e = json.loads(l)
        except Exception: continue
        with lock: ev.append((time.time() - t0, e))
threading.Thread(target=rd, daemon=True).start()
def send(text):
    p.stdin.write(json.dumps({"type": "user", "message": {"role": "user", "content": text}}) + "\n"); p.stdin.flush()
def ctl(sub):
    rid = str(uuid.uuid4()); p.stdin.write(json.dumps({"type": "control_request", "request_id": rid, "request": {"subtype": sub}}) + "\n"); p.stdin.flush(); return rid
def wait(pred, timeout=90, start=0):
    end = time.time() + timeout
    while time.time() < end:
        with lock:
            for i, (t, e) in enumerate(ev[start:], start):
                if pred(e): return i, t, e
        time.sleep(0.2)
    return None, None, None
is_result = lambda e: e.get("type") == "result"
send("Reply with just: ONE")
i, t, e = wait(lambda e: e.get("subtype") == "init"); print(f"{t:.1f}s init sock={e and e.get('messaging_socket_path')}")
i, t, e = wait(is_result); print(f"{t:.1f}s result1 {e['result']!r} cost={e['total_cost_usd']} alive={p.poll() is None}")
time.sleep(5); print("still alive after idle 5s:", p.poll() is None)
n = len(ev); send("Reply with just: TWO"); i, t, e = wait(is_result, start=n); print(f"{t:.1f}s result2 {e['result']!r} cost={e['total_cost_usd']} (cumulative?)")
# busy + queued stdin message
n = len(ev); send("Run `sleep 10` with Bash, then reply SLEPT"); time.sleep(4); send("Second queued message: reply QUEUED")
i, t, e = wait(is_result, start=n); print(f"{t:.1f}s result3 {e['result']!r}")
i2, t2, e2 = wait(is_result, start=i + 1, timeout=30); print(f"{t2 and round(t2,1)}s result4 {e2 and e2['result']!r}")
# socket injection into headless
n = len(ev); print("socket exists:", os.path.exists(sockp)); sock_send(sockp, "Reply with just: VIA-SOCKET", session_id=sid)
i, t, e = wait(is_result, start=n, timeout=30); print(f"{t and round(t,1)}s socket result {e and e['result']!r}")
with lock: print("   events after socket send:", [(x.get('type'), x.get('subtype')) for _, x in ev[n:n+8]])
# interrupt
n = len(ev); send("Run `sleep 30` with Bash then reply LATE"); wait(lambda e: e.get("type") == "assistant", start=n); time.sleep(2)
rid = ctl("interrupt"); i, t, e = wait(is_result, start=n, timeout=20); print(f"{t and round(t,1)}s after interrupt result subtype={e and e.get('subtype')} {e and str(e.get('result'))[:80]!r}")
with lock: print("   ctl responses:", [x for _, x in ev[n:] if x.get('type') == 'control_response'][:2])
with lock: print("   all types seen:", sorted({(x.get('type'), x.get('subtype')) for _, x in ev}, key=str))
p.stdin.close(); p.wait(15); print("exit on stdin close rc=", p.returncode, "sock gone:", not os.path.exists(sockp))
print("hooks:", [h['tag'] for h in hooks() if h['env_run'] == 'h1'][-12:])
