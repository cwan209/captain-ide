"""Run a command in a pseudo-terminal of a given size and relay bytes both ways.

The black-box TUI tests need a real TTY for `capi tui` and `capi run attach`. Node needs a native
module for that (node-pty), which only core and daemon may use, so this stdlib script does it:
stdin -> pty, pty -> stdout, exit with the child's code.

usage: python3 pty-relay.py COLS ROWS -- CMD [ARGS...]
"""
import fcntl
import os
import pty
import select
import signal
import struct
import sys
import termios


def main() -> int:
    cols, rows = int(sys.argv[1]), int(sys.argv[2])
    cmd = sys.argv[sys.argv.index("--") + 1 :]
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(cmd[0], cmd)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    stdin = sys.stdin.fileno()
    stdout = sys.stdout.fileno()
    open_in = True
    while True:
        fds = [fd] + ([stdin] if open_in else [])
        ready, _, _ = select.select(fds, [], [], 0.5)
        if fd in ready:
            try:
                data = os.read(fd, 65536)
            except OSError:
                data = b""
            if not data:
                break
            try:
                os.write(stdout, data)
            except BrokenPipeError:
                # The test went away (it failed or timed out): take the child down with us.
                os.kill(pid, signal.SIGTERM)
                break
        if open_in and stdin in ready:
            data = os.read(stdin, 65536)
            if not data:
                open_in = False
            else:
                os.write(fd, data)
    _, status = os.waitpid(pid, 0)
    return os.waitstatus_to_exitcode(status)


if __name__ == "__main__":
    sys.exit(main())
