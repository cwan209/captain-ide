#!/usr/bin/env python3 -I
# relay.py RUNDIR CMD... : run CMD in a pty inside this terminal; bytes pass through unchanged.
# Extra input can be injected via RUNDIR/relay.sock (JSON lines: {"input": str} | {"spawn": [argv]} | {"quit": 1}).
import os, sys, pty, tty, termios, fcntl, struct, signal, socket, select, json, time
rundir = sys.argv[1]; argv = sys.argv[2:]
os.makedirs(rundir, exist_ok=True)
log = open(os.path.join(rundir, 'relay.log'), 'a', buffering=1)
def winsz():
    return fcntl.ioctl(0, termios.TIOCGWINSZ, b'\0' * 8)
state = {'pid': None, 'fd': None}
def spawn(a):
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(a[0], a)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, winsz())
    state['pid'], state['fd'] = pid, fd
    log.write(f'{time.time():.3f} spawn {pid} {a}\n')
def onwinch(*_):
    if state['fd'] is not None:
        try:
            fcntl.ioctl(state['fd'], termios.TIOCSWINSZ, winsz())
            os.kill(state['pid'], signal.SIGWINCH)
        except OSError: pass
    r, c = struct.unpack('HHHH', winsz())[:2]
    log.write(f'{time.time():.3f} winch {c}x{r}\n')
signal.signal(signal.SIGWINCH, onwinch)
sp = os.path.join(rundir, 'relay.sock')
try: os.unlink(sp)
except FileNotFoundError: pass
srv = socket.socket(socket.AF_UNIX); srv.bind(sp); srv.listen(4)
open(os.path.join(rundir, 'tty'), 'w').write(os.ttyname(0) + '\n')
old = termios.tcgetattr(0); tty.setraw(0)
spawn(argv)
clients = []
try:
    while True:
        fds = [0, srv] + clients + ([state['fd']] if state['fd'] is not None else [])
        try: r, _, _ = select.select(fds, [], [], 1.0)
        except InterruptedError: continue
        for f in r:
            if f == 0:
                d = os.read(0, 65536)
                if state['fd'] is not None: os.write(state['fd'], d)
            elif f is srv:
                c, _ = srv.accept(); c.setblocking(True); clients.append(c)
            elif f == state['fd']:
                try: d = os.read(f, 65536)
                except OSError: d = b''
                if not d:
                    os.close(f); _, st = os.waitpid(state['pid'], 0)
                    log.write(f'{time.time():.3f} exit {st}\n'); state['fd'] = None
                else:
                    os.write(1, d)
            else:
                d = f.recv(65536)
                if not d:
                    clients.remove(f); f.close(); continue
                for line in d.decode().splitlines():
                    if not line.strip(): continue
                    m = json.loads(line)
                    if 'input' in m and state['fd'] is not None:
                        os.write(state['fd'], m['input'].encode())
                    elif 'spawn' in m: spawn(m['spawn'])
                    elif 'quit' in m: raise SystemExit
                f.sendall(b'ok\n')
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, old)
