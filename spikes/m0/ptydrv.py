"""Tiny pty driver for M0 spikes. Spawns a command in a pty, mirrors output to a log,
and exposes helpers: wait_screen(regex), wait_hook(tag), keys(bytes), sock_send(path,text)."""
import os, pty, select, time, json, re, socket, uuid, sys, signal

S = "/private/tmp/claude-501/s/591079549610/scratchpad"
HOOKLOG = f"{S}/logs/hooks.jsonl"
ANSI = re.compile(rb"\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[()][0-9A-Za-z]|\x1b[=>78DEHMc]")

class Pty:
    def __init__(self, argv, log, env=None, cwd=None, cols=120, rows=40):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            if cwd: os.chdir(cwd)
            os.execvpe(argv[0], argv, env or os.environ)
        import fcntl, termios, struct
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.buf = b""; self.log = open(log, "wb"); self.t0 = time.time()
    def pump(self, t=0.1):
        end = time.time() + t
        while True:
            r, _, _ = select.select([self.fd], [], [], max(0, end - time.time()))
            if not r: return
            try: d = os.read(self.fd, 65536)
            except OSError: return
            if not d: return
            self.buf += d; self.log.write(d); self.log.flush()
    def text(self, last=4000):
        return ANSI.sub(b"", self.buf[-last:]).decode("utf8", "replace")
    def wait_screen(self, rx, timeout=60):
        end = time.time() + timeout
        while time.time() < end:
            self.pump(0.2)
            if re.search(rx, self.text(8000)): return True
        return False
    def keys(self, b):
        os.write(self.fd, b if isinstance(b, bytes) else b.encode())
    def alive(self):
        return os.waitpid(self.pid, os.WNOHANG) == (0, 0)
    def kill(self):
        try: os.kill(self.pid, signal.SIGTERM)
        except ProcessLookupError: pass

def hooks(since=0):
    out = []
    try:
        for l in open(HOOKLOG):
            try: out.append(json.loads(l))
            except Exception: pass
    except FileNotFoundError: pass
    return out[since:]

def wait_hook(tag, p=None, start=0, timeout=90):
    end = time.time() + timeout
    while time.time() < end:
        if p: p.pump(0.3)
        else: time.sleep(0.3)
        for h in hooks(start):
            if h["tag"] == tag: return h
    return None

def mark(): return len(hooks())

def sock_send(path, text, session_id=None, priority=None, from_addr=None):
    f = {"type": "user", "message": {"role": "user", "content": text}, "msg_id": str(uuid.uuid4())}
    if session_id: f["session_id"] = session_id
    if priority: f["priority"] = priority
    if from_addr: f["from"] = from_addr
    s = socket.socket(socket.AF_UNIX); s.connect(path)
    s.sendall((json.dumps(f) + "\n").encode()); time.sleep(0.3); s.close()
    return f["msg_id"]

def clean_env(extra=None):
    e = {k: os.environ[k] for k in ("HOME", "USER", "TMPDIR") if k in os.environ}
    e.update(SHELL="/bin/zsh", TERM="xterm-256color", LANG="en_US.UTF-8", LOGNAME=e.get("USER", ""),
             PATH=f"{os.environ['HOME']}/.local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin")
    e.update(extra or {})
    return e
