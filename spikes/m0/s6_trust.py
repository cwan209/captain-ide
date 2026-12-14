# Spike 6: does a fresh dir under a trusted parent (~/repos) show the trust dialog? With/without project hooks.
import sys, time, os, shutil, subprocess
sys.path.insert(0, os.path.dirname(__file__)); from ptydrv import *
base = "/Users/lukewang/repos/captain-ide/.claude/worktrees"
for name, hooks_ in (("m0-trust-plain", False), ("m0-trust-hooks", True)):
    d = f"{base}/{name}"; os.makedirs(f"{d}/.claude", exist_ok=True); subprocess.run(["git", "init", "-q", d])
    if hooks_: shutil.copy(f"{base}/m0-spike-proj/.claude/settings.json", f"{d}/.claude/settings.json")
    p = Pty(["claude", "--model", "haiku", "--settings", f"{S}/run.settings.json"], f"{S}/logs/s6-{name}.pty", env=clean_env(), cwd=d)
    trust = p.wait_screen(r"Itrustthisfolder|I trust this folder", 8)
    print(name, "trust dialog:", trust, "| prompt visible:", bool(re.search(r"❯\s", p.text(3000))))
    p.kill(); time.sleep(1)
