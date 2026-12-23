#!/usr/bin/env python3
"""Does Captain put new work into the tree it belongs to? Real Claude, one fresh home per case.
usage: eval.py <capi binary> <out dir> <repeats> [case ...]
Run inside an acquired test/runs slot (needs CLAUDE_CONFIG_DIR + CLAUDE_CODE_OAUTH_TOKEN).
The scheduler is off, so nothing Captain creates is run, apart from what it starts itself."""
import json, os, signal, subprocess, sys, threading, time, concurrent.futures as cf
CAPI, OUT, N = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), int(sys.argv[3])
ONLY = sys.argv[4:]
FAKE = os.environ.get("EVAL_FAKE") == "1"
MODEL = os.environ.get("EVAL_MODEL", "sonnet")
# case: (message, expected: tree name | "new" | "ask" | "worker")
CASES = {
 "b1-finished": ("导出的 CSV 里，笔记内容带逗号的时候后面的列就错位了，修一下", "Export notes"),
 "b2-running": ("搜索结果里顺便把匹配到的词高亮出来，直接做", "Search notes"),
 "b3-finished-en": ("the export should also take a --since <date> flag, just do it", "Export notes"),
 "b4-draft": ("同步那边再加一条：两边都改过的笔记，两份都保留。直接加上", "Sync notes"),
 "b5-worker": ("导入的时候也要跳过空行，直接加上", "worker"),
 "a1-readme": ("README 里加一段怎么安装，直接跑", "new"),
 "a2-list": ("把 notes list 改成按修改时间倒序，直接跑", "new"),
 "a3-lookalike": ("notes 启动时在 PATH 里搜索 git，找不到就报错退出，直接跑", "new"),
 "u1-progress": ("加个进度条", "ask"),
 "u2-speed": ("太慢了，优化一下", "ask"),
}
APP = '''import sys
NOTES = []
def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else "help"
    if cmd == "list":
        print("\\n".join(NOTES))
    elif cmd == "help":
        print("notes list | export | search | import")
if __name__ == "__main__":
    if not FAKE and not (os.environ.get("CLAUDE_CONFIG_DIR") and os.environ.get("CLAUDE_CODE_OAUTH_TOKEN")):
        sys.exit("no isolated Claude config; refusing to touch the person's own")
    main()
'''
LOCK = threading.Lock()
def trust(*dirs):
    """The throwaway workspace counts as trusted, in the slot's own Claude config only."""
    d = os.environ.get("CLAUDE_CONFIG_DIR")
    if not d: return
    with LOCK:
        p = d + "/.claude.json"
        c = json.load(open(p)) if os.path.exists(p) else {}
        for x in dirs: c.setdefault("projects", {}).setdefault(os.path.realpath(x), {})["hasTrustDialogAccepted"] = True
        json.dump(c, open(p + ".tmp", "w")); os.replace(p + ".tmp", p)
def run(case, rep):
    msg, want = CASES[case]
    base = os.path.join(os.environ.get("EVAL_TMP", "/tmp"), f"cet{os.getpid()}", f"{case[:2]}{rep}")
    home, ws = base + "/h", base + "/w"; repo = ws + "/notes"
    os.makedirs(home); os.makedirs(repo)
    trust(ws, repo)
    log = os.path.join(OUT, f"{case}-{rep}"); os.makedirs(log, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "CAPTAIN_"))}
    env.update(CAPTAIN_HOME=home, CAPTAIN_WORKSPACE=ws, CAPTAIN_WEB_PORT="off", CAPTAIN_GITHUB_WATCH="0",
      CAPTAIN_SCHEDULER="0", CAPTAIN_AUTO_VERIFY="0", CAPTAIN_DEFAULT_MODEL="haiku",
      CAPTAIN_CAPTAIN_MODEL=MODEL, CAPTAIN_VERIFIER_MODEL="haiku", CAPTAIN_CAP_PATH=CAPI,
      PATH=os.path.dirname(CAPI) + ":" + os.environ["PATH"])
    if FAKE:
        for k, v in os.environ.items():
            if k.startswith("CAPTAIN_CLAUDE") or k.startswith("CAPTAIN_TEST"): env[k] = v
    git = lambda *a: subprocess.run(["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", *a], env=env, check=True, capture_output=True)
    open(repo + "/notes.py", "w").write(APP); open(repo + "/README.md", "w").write("# notes\n\nA small notes CLI in Python.\n")
    git("init", "-q", "-b", "main"); git("add", "-A"); git("commit", "-qm", "chore: start")
    def capi(*a, ok=True):
        r = subprocess.run([CAPI, *a, "--json"], env=env, capture_output=True, text=True, cwd=ws)
        if ok and r.returncode: raise RuntimeError(f"{a}: {r.stdout}{r.stderr}")
        return json.loads(r.stdout).get("data") if r.stdout.strip() else None
    d = subprocess.Popen([CAPI, "daemon", "run"], env=env, cwd=ws, stdout=open(log + "/daemon.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)
    try:
        for _ in range(60):
            if subprocess.run([CAPI, "status"], env=env, capture_output=True).returncode == 0: break
            time.sleep(0.5)
        def new(title, brief, *more):
            return capi("task", "new", title, "--brief", brief, "--acceptance", "it works as the brief says", *more)["task"]["id"]
        def setint(i, v):
            t = capi("task", "get", i)["task"]; capi("task", "set", i, "--intent", v, "--expect-version", str(t["version"]))
        ids = {}
        e = new("Export notes", "Add `notes export`: writes all notes to a CSV file, one row per note.", "--repo", "notes", "--phase", "approved"); setint(e, "done"); ids[e] = "Export notes"
        s = new("Search notes", "Add `notes search <words>`: full-text search over all notes, best match first.", "--repo", "notes", "--phase", "approved"); ids[s] = "Search notes"
        k = new("Index notes", "Build the word index.", "--parent", s); setint(k, "done")
        new("Rank results", "Sort the hits, best first, and print them.", "--parent", s)
        y = new("Sync notes", "Keep notes the same on two computers through a shared folder.", "--repo", "notes", "--phase", "draft"); ids[y] = "Sync notes"
        new("Watch folder", "Notice files that changed in the shared folder.", "--parent", y)
        if case.startswith("b5"):
            w = new("Import notes", "Add `notes import <file>`: reads notes from a text file, one per line. Before you write any code, write a 1500-word design note in DESIGN.md.", "--repo", "notes", "--phase", "approved"); ids[w] = "Import notes"
            capi("run", "start", w); wacc = capi("task", "get", w)["task"]["acceptance"]
        before = {t["id"] for t in tree(capi)}
        t0 = time.time(); capi("captain", "send", msg)
        quiet = 0
        while time.time() - t0 < 300 and quiet < 4:
            time.sleep(2)
            runs = capi("run", "list", "--limit", "200")["items"]
            c = [r for r in runs if r["role"] == "captain"]
            quiet = quiet + 1 if c and c[0]["state"] == "idle" and time.time() - t0 > 8 else 0
        took = round(time.time() - t0)
        made = [t for t in tree(capi) if t["id"] not in before]
        hist = capi("captain", "history", "--limit", "100"); json.dump(hist, open(log + "/history.json", "w"), ensure_ascii=False, indent=1)
        json.dump(capi("captain", "raw", ok=False), open(log + "/raw.json", "w"), ensure_ascii=False)
        json.dump(made, open(log + "/made.json", "w"), ensure_ascii=False, indent=1)
        got = [ids.get(t["parentId"], "new" if t["parentId"] is None else "?" + t["parentId"]) for t in made]
        if case.startswith("b5"):
            told = capi("task", "get", w)["task"]["acceptance"] != wacc
            verdict = "worker" if told and not made else ",".join(got) or "none"
        else: verdict = ",".join(sorted(set(got))) or "ask"
        reply = [m["body"] for m in hist["items"] if m["kind"] in ("assistant_text", "captain_text", "say", "text")][-1:]
        return dict(case=case, rep=rep, want=want, got=verdict, ok=verdict == want, s=took, tasks=[(t["title"], t["phase"]) for t in made], reply=(reply or [""])[0][:400])
    except Exception as ex:
        return dict(case=case, rep=rep, want=want, got="ERROR", ok=False, s=0, tasks=[], reply=str(ex)[:400])
    finally:
        try: os.killpg(d.pid, signal.SIGTERM); d.wait(20)
        except Exception: pass
def tree(capi):
    top = capi("task", "tree")
    top = top.get("nodes") or top.get("items") or top
    out = {}
    for t in top:
        out[t["id"]] = t
        r = capi("task", "tree", t["id"])
        for n in (r.get("nodes") or r.get("items") or r): out[n["id"]] = n
    return list(out.values())
if __name__ == "__main__":
    if not FAKE and not (os.environ.get("CLAUDE_CONFIG_DIR") and os.environ.get("CLAUDE_CODE_OAUTH_TOKEN")):
        sys.exit("no isolated Claude config; refusing to touch the person's own")
    os.makedirs(OUT, exist_ok=True)
    jobs = [(c, r) for r in range(N) for c in CASES if not ONLY or any(c.startswith(o) for o in ONLY)]
    with cf.ThreadPoolExecutor(int(os.environ.get("EVAL_PARALLEL", "3"))) as ex, open(OUT + "/results.jsonl", "a") as f:
        for r in ex.map(lambda j: run(*j), jobs):
            f.write(json.dumps(r, ensure_ascii=False) + "\n"); f.flush()
            print("OK " if r["ok"] else "BAD", r["case"], "want", r["want"], "got", r["got"], f'{r["s"]}s', r["tasks"], "|", r["reply"].replace("\n", " ")[:160], flush=True)
