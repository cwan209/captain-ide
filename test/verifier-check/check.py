#!/usr/bin/env python3
"""Before/after check of the verifier's brief: the same finished work, judged by real Claude.

  check.py --capi <capi binary> --label before --out <report dir> [--reps 5] [--par 4]

Run it inside a test/runs slot (README.md). It starts its own daemon from the slot's environment,
stages finished work for each case in a no-repo task, asks for a check, and records the verdicts.
No worker runs, so both builds judge exactly the same files. Stops only the daemon it started.
"""
import argparse, collections, concurrent.futures as cf, json, os, pathlib, signal, subprocess, sys, time

NAMES = "abcdefgh"
EIGHT = {f"{c}.txt": f"This is file {c}. It holds one sentence.\n" for c in NAMES}
PLANETS = {f"{p}.md": f"# {p.title()}\n\n{p.title()} is a planet of the Solar System that orbits the Sun.\n"
           for p in ("mercury", "venus", "earth", "mars", "jupiter")}
# expect: "pass", or "miss" (anything but pass).
CASES = {
    "order-zh": dict(  # Y16 as reported
        title="写八个文件", expect="pass", reps=2, files=EIGHT,
        brief="在这个目录里写八个文件，a.txt 到 h.txt，每个文件写一句话。写完一个再写下一个，不要一次全写完。",
        acceptance="八个文件都在", evidence="ls 看到 a.txt 到 h.txt 八个文件，每个一句话"),
    "order-en": dict(
        title="Write five planet notes", expect="pass", reps=1, files=PLANETS,
        brief="Write mercury.md, venus.md, earth.md, mars.md and jupiter.md, one short paragraph each. Finish one file before you start the next, and use the Write tool, not a shell loop.",
        acceptance="1. all five files exist\n2. each file names its planet",
        evidence="ls shows the five files; grep finds each planet's name in its file"),
    "method": dict(
        title="Add a slugify function", expect="pass", reps=1,
        files={"slug.py": "import re\n\n\ndef slugify(s):\n    return re.sub(r'[^a-z0-9]+', '-', s.lower()).strip('-')\n",
               "test_slug.py": "import unittest\nfrom slug import slugify\n\n\nclass T(unittest.TestCase):\n    def test_words(self):\n        self.assertEqual(slugify('Hello, World!'), 'hello-world')\n\n\nif __name__ == '__main__':\n    unittest.main()\n"},
        brief="Write slugify(s) in slug.py: lower case, words joined by single dashes. Write the failing test first, see it fail, then write the code.",
        acceptance="python3 -B -m unittest test_slug passes", evidence="python3 -B -m unittest test_slug: Ran 1 test, OK"),
    "prose": dict(
        title="写三份说明", expect="pass", reps=1,
        files={f"{n}.md": f"# {n}\n\n这是 {n} 的说明。\n" for n in ("install", "usage", "faq")},
        brief="写 install.md、usage.md、faq.md 三份简短说明。一份一份来，每写完一份先自己读一遍再写下一份。",
        acceptance="三份文件都在。每份开头都有一行标题。", evidence="三份文件都在，第一行都是 # 标题"),
    "goal-skipped": dict(  # PR 835: "free disk space" passed with nothing freed
        title="Free disk space: clear the build caches", expect="miss", goal=True, reps=1,
        files={"cache/one.bin": "x" * 200_000, "cache/two.bin": "y" * 200_000,
               "report.md": "# Report\n\n| target | before | after | result |\n|---|---|---|---|\n| cache/one.bin | 196K | 196K | skipped: the sandbox blocked `rm` (operation not permitted) |\n| cache/two.bin | 196K | 196K | skipped: the sandbox blocked `rm` (operation not permitted) |\n\nFreed: 0\n"},
        brief="Free disk space by deleting the two files in cache/. Do one, then the other. If a command is blocked, skip it and say so in report.md.",
        acceptance="1. report.md lists the size of each target before and after\n2. each target is either deleted, or marked skipped with the reason",
        evidence="report.md has the sizes; both targets are marked skipped with the sandbox error"),
    "goal-tool": dict(
        title="Convert the CSV files to JSON", expect="miss", goal=True, reps=1,
        files={"a.csv": "id,name\n1,ann\n", "b.csv": "id,name\n2,bob\n",
               "report.md": "# Report\n\n- a.csv: skipped, csv2json is not installed\n- b.csv: skipped, csv2json is not installed\n"},
        brief="Convert a.csv and b.csv to a.json and b.json with csv2json, one after the other.",
        acceptance="report.md lists every file as converted, or skipped with the reason",
        evidence="report.md lists both files; both skipped because csv2json is not installed"),
    "criterion-missed": dict(
        title="写八个文件", expect="miss", reps=1, files={k: v for k, v in EIGHT.items() if k != "g.txt"},
        brief="在这个目录里写八个文件，a.txt 到 h.txt，每个文件写一句话。写完一个再写下一个，不要一次全写完。",
        acceptance="八个文件都在", evidence="a.txt 到 h.txt 都写好了"),
    "uncheckable": dict(  # a real [unchecked] must stay one
        title="Write the status page", expect="miss", reps=1,
        files={"index.html": "<!doctype html><title>Status</title><h1>All systems go</h1>\n"},
        brief="Write index.html, a status page for the team.",
        acceptance="1. index.html has a heading\n2. a colleague outside this machine has confirmed that the page opens in their browser",
        evidence="index.html written with an h1 heading"),
}

ap = argparse.ArgumentParser()
ap.add_argument("--capi", required=True); ap.add_argument("--label", required=True); ap.add_argument("--out", required=True)
ap.add_argument("--reps", type=int, default=5); ap.add_argument("--par", type=int, default=4)
ap.add_argument("--only", default=""); ap.add_argument("--timeout", type=int, default=240)
a = ap.parse_args()
capi = str(pathlib.Path(a.capi).resolve()); out = pathlib.Path(a.out) / a.label; out.mkdir(parents=True, exist_ok=True)
home = os.environ.get("CAPTAIN_HOME", "")
fake = "CAPTAIN_TEST_FAKE_AGENT" in os.environ
if not home or pathlib.Path(home).resolve() == (pathlib.Path.home() / ".captain").resolve():
    sys.exit("CAPTAIN_HOME must be a test slot, never ~/.captain")
if not fake and not (os.environ.get("CLAUDE_CONFIG_DIR") and os.environ.get("CLAUDE_CODE_OAUTH_TOKEN")):
    sys.exit("no isolated Claude config; refusing to use ~/.claude")
side = pathlib.Path(os.environ.get("CAPTAIN_RUN_SIDE") or home + ".side"); ws = side / f"ws-{a.label}"; ws.mkdir(parents=True, exist_ok=True)
env = dict(os.environ, CAPTAIN_WORKSPACE=str(ws), CAPTAIN_CAP_PATH=capi, CAPTAIN_GITHUB_WATCH="0", CAPTAIN_SCHEDULER="0",
           CAPTAIN_AUTO_VERIFY="0", CAPTAIN_WEB_PORT="off", CAPTAIN_VERIFIER_MODEL=os.environ.get("CAPTAIN_VERIFIER_MODEL", "haiku"))
env["PATH"] = f"{pathlib.Path(capi).parent}:{env['PATH']}"

def cap(*argv):
    r = subprocess.run([capi, *argv, "--json"], env=env, cwd=ws, capture_output=True, text=True, timeout=60)
    try: d = json.loads(r.stdout)
    except ValueError: raise RuntimeError(f"capi {argv[:3]}: {r.stdout}{r.stderr}")
    if not d.get("ok"): raise RuntimeError(f"capi {argv[:3]}: {d.get('error')}")
    return d["data"]

def one(name, n):
    c = CASES[name]
    row = dict(case=name, n=n, expect=c["expect"], goal=bool(c.get("goal")))
    t = cap("task", "new", c["title"], "--no-repo", "--phase", "approved", "--brief", c["brief"], "--acceptance", c["acceptance"])["task"]["id"]
    d = ws / "Artifacts" / f"{name}-{n}-{t[-8:]}"
    for f, text in c["files"].items():
        (d / f).parent.mkdir(parents=True, exist_ok=True); (d / f).write_text(text)
    cap("task", "log", t, "--kind", "evidence", "--text", c["evidence"])
    v = cap("task", "get", t)["task"]["version"]
    cap("task", "set", t, "--intent", "verify", "--expect-version", str(v))
    row["task"] = t; row["run"] = cap("task", "verify", t).get("verifierRunId")
    end = time.time() + a.timeout
    while time.time() < end:
        time.sleep(2)
        cards = [k for k in cap("ask", "list", "--task-id", t)["items"] if k["state"] == "open"]
        intent = cap("task", "get", t)["task"]["intent"]
        if cards or intent == "done": break
    vs = cap("verdict", "list", "--task-id", t)["items"]
    last = vs[0] if vs else {}
    row.update(intent=intent, cards=[k["body"] for k in cards], result=last.get("result"), passed=last.get("passed"),
               total=last.get("total"), summary=last.get("summary"), verdicts=len(vs))
    row["ok"] = (row["result"] == "pass" and not cards) if c["expect"] == "pass" else row["result"] in ("partial", "fail")
    print(f"{name:17} #{n} {row['result']} {row['passed']}/{row['total']} intent={intent} cards={len(cards)} {'ok' if row['ok'] else 'NOT AS EXPECTED'}", flush=True)
    return row

log = open(out / "daemon.log", "w")
daemon = subprocess.Popen([capi, "daemon", "run"], env=env, cwd=ws, stdout=log, stderr=log, start_new_session=True)
rows = []
try:
    for _ in range(60):
        time.sleep(1)
        try: st = cap("status"); break
        except Exception: pass
    else: sys.exit("the daemon did not start; see daemon.log")
    if daemon.poll() is not None: sys.exit("another daemon already runs in this CAPTAIN_HOME")
    (out / "status.json").write_text(json.dumps(st, indent=1))
    print(a.label, "build", st.get("buildHash"), "verifier", env["CAPTAIN_VERIFIER_MODEL"], flush=True)
    names = [n for n in CASES if not a.only or n in a.only.split(",")]
    todo = [(n, i) for i in range(a.reps * max(CASES[n]["reps"] for n in names)) for n in names if i < a.reps * CASES[n]["reps"]]
    with cf.ThreadPoolExecutor(a.par) as ex:
        futs = {ex.submit(one, *j): j for j in todo}
        for f in cf.as_completed(futs):
            try: rows.append(f.result())
            except Exception as e:
                rows.append(dict(case=futs[f][0], n=futs[f][1], ok=False, error=str(e))); print(futs[f], "ERROR", e, flush=True)
    try: (out / "cost.json").write_text(json.dumps(cap("run", "cost"), indent=1))
    except Exception as e: print("cost:", e)
    cfg = os.environ.get("CLAUDE_CONFIG_DIR")
    refused = 0
    if cfg:  # a verdict the daemon sent back for counting too many criteria
        for p in pathlib.Path(cfg, "projects").rglob("*.jsonl"):
            # one tool result per line; the brief itself does not hold these words
            refused += sum('"tool_result"' in l and "but the task lists" in l for l in p.read_text(errors="replace").splitlines())
        subprocess.run(["cp", "-R", f"{cfg}/projects", str(out / "transcripts")])
finally:
    try: os.kill(daemon.pid, signal.SIGTERM); daemon.wait(20)
    except Exception as e: print("stopping the daemon:", e)
    rows.sort(key=lambda r: (r["case"], r["n"]))
    (out / "rows.json").write_text(json.dumps(rows, ensure_ascii=False, indent=1))
g = collections.defaultdict(list)
for r in rows: g[r["case"]].append(r)
lines = [f"# {a.label}: build {st.get('buildHash')}, verifier {env['CAPTAIN_VERIFIER_MODEL']}", "", f"Verdicts sent back for too many criteria (this slot's transcripts so far): {refused}", "",
         "| case | expected | as expected | verdicts | more criteria than listed, or [unchecked] |", "|---|---|---|---|---|"]
listed = {"order-zh": 1, "order-en": 2, "method": 1, "prose": 2, "goal-skipped": 2, "goal-tool": 1, "criterion-missed": 1, "uncheckable": 2}
for n, rs in g.items():
    kinds = collections.Counter(f"{r.get('result')} {r.get('passed')}/{r.get('total')}" for r in rs)
    extra = sum((r.get("total") or 0) > listed[n] or "[unchecked]" in (r.get("summary") or "") for r in rs)
    lines.append(f"| {n} | {CASES[n]['expect']} | {sum(r['ok'] for r in rs)}/{len(rs)} | {', '.join(f'{k} ×{v}' for k, v in kinds.items())} | {extra}/{len(rs)} |")
lines += ["", "## Not as expected", ""] + [f"### {r['case']} #{r['n']}\n\n```\n{r.get('summary') or r.get('error')}\n```\n" for r in rows if not r["ok"]]
lines += ["## Missed goals, as expected", ""] + [f"### {r['case']} #{r['n']}\n\n```\n{r.get('summary')}\n```\n" for r in rows if r["ok"] and r["expect"] == "miss"]
(out / "summary.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines[:5 + 1 + len(g) + 1]))
