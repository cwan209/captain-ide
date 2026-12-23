//! A program on a pseudo-terminal. Our own thin layer over openpty + fork/exec rather than
//! portable-pty's spawn: the daemon needs the child as session and process-group leader (it
//! signals `-pid`), an exact environment, and numeric exit signals, which portable-pty turns into
//! locale-dependent strings.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// How the child's environment is built.
#[derive(Debug, Clone)]
pub enum Env {
    /// The caller's environment plus these variables (later entries win).
    Inherit(Vec<(String, String)>),
    /// Exactly these variables and nothing else.
    Exact(Vec<(String, String)>),
}

#[derive(Debug, Clone)]
pub struct PtySpec {
    /// Program and arguments; empty = the user's login shell (`$SHELL`, else `/bin/sh`).
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Env,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

#[derive(Debug)]
pub struct Pty {
    master: File,
    child: Child,
    pid: u32,
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows.max(1),
        ws_col: cols.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

impl Pty {
    #[allow(unsafe_code)]
    pub fn spawn(spec: &PtySpec) -> io::Result<Pty> {
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        // macOS declares the winsize argument `*mut`, Linux `*const`; `*mut` coerces to both.
        let mut ws = winsize(spec.cols, spec.rows);
        // SAFETY: out-pointers are valid; name and termios may be null per openpty(3).
        let rc = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut ws,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openpty succeeded, so both are fresh descriptors we now own.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        set_cloexec(&master)?;
        set_cloexec(&slave)?;

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        let mut cmd = if let Some((prog, args)) = spec.argv.split_first() {
            let mut c = Command::new(prog);
            c.args(args);
            c
        } else {
            let mut c = Command::new(&shell);
            // A leading dash makes it a login shell, as a terminal window would start it.
            let name = shell.rsplit('/').next().unwrap_or("sh");
            c.arg0(format!("-{name}"));
            c
        };
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        match &spec.env {
            Env::Inherit(extra) => {
                cmd.envs(extra.iter().map(|(k, v)| (k, v)));
            }
            Env::Exact(vars) => {
                cmd.env_clear();
                cmd.envs(vars.iter().map(|(k, v)| (k, v)));
            }
        }
        cmd.stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                // stdin is the pty slave: make it our controlling terminal.
                #[allow(clippy::cast_lossless, clippy::useless_conversion)]
                if libc::ioctl(0, libc::TIOCSCTTY.into(), 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        let pid = child.id();
        Ok(Pty {
            master: File::from(master),
            child,
            pid,
        })
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// A second handle on the master for a reader thread; reads end with EOF or EIO once the
    /// program and everything holding the slave are gone.
    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.master.try_clone()?))
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.master.write_all(bytes)?;
        self.master.flush()
    }

    #[allow(unsafe_code)]
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let ws = winsize(cols, rows);
        // SAFETY: valid fd and a valid winsize for TIOCSWINSZ.
        #[allow(clippy::cast_lossless, clippy::useless_conversion)]
        let rc = unsafe {
            libc::ioctl(
                self.master.as_raw_fd(),
                libc::TIOCSWINSZ.into(),
                &raw const ws,
            )
        };
        if rc == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Signals the whole process group, so helpers the program started go too.
    #[allow(unsafe_code)]
    pub fn kill(&self, signal: i32) -> io::Result<()> {
        let pgid = i32::try_from(self.pid).map_err(io::Error::other)?;
        // SAFETY: kill(2) has no memory-safety preconditions.
        if unsafe { libc::kill(-pgid, signal) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Something that blocks until the program itself has exited, without holding the pty: reads of
    /// the pty end only once everything that has it open is gone, a job left in the background too.
    #[must_use]
    pub fn exit_watch(&self) -> ExitWatch {
        ExitWatch(self.pid)
    }

    /// Whether a program the shell started has the terminal now (vim, a build), rather than the
    /// shell waiting at its prompt. A job in the background does not count.
    #[must_use]
    #[allow(unsafe_code)]
    pub fn runs_something(&self) -> bool {
        // SAFETY: tcgetpgrp only reads the state of a valid fd.
        let front = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        // 0 or -1: nothing has it, or the program is gone.
        front > 0 && i32::try_from(self.pid).is_ok_and(|shell| shell != front)
    }

    pub fn wait(&mut self) -> io::Result<Exit> {
        let st = self.child.wait()?;
        Ok(Exit {
            code: st.code(),
            signal: st.signal(),
        })
    }

    pub fn try_wait(&mut self) -> io::Result<Option<Exit>> {
        Ok(self.child.try_wait()?.map(|st| Exit {
            code: st.code(),
            signal: st.signal(),
        }))
    }
}

/// See [`Pty::exit_watch`].
#[derive(Debug)]
pub struct ExitWatch(u32);

impl ExitWatch {
    /// Leaves the exit status for [`Pty::wait`]. An error means there is nothing to wait for.
    #[allow(unsafe_code)]
    pub fn wait(self) -> io::Result<()> {
        loop {
            // SAFETY: an all-zero siginfo_t is valid, and waitid only writes to it.
            let rc = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(
                    libc::P_PID,
                    self.0,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if rc == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

#[allow(unsafe_code)]
fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: fcntl on a descriptor we own.
    let rc = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    if rc == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(argv: &[&str]) -> PtySpec {
        PtySpec {
            argv: argv.iter().map(|s| (*s).to_string()).collect(),
            cwd: None,
            env: Env::Exact(vec![("PATH".into(), "/usr/bin:/bin".into())]),
            cols: 80,
            rows: 24,
        }
    }

    fn read_all(p: &Pty) -> String {
        let mut r = p.reader().expect("reader");
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        // EIO on Linux once the slave closes; EOF on macOS.
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn exact_env_and_session_leader() {
        let mut p = Pty::spawn(&spec(&[
            "/bin/sh",
            "-c",
            "echo env=$(env | wc -l | tr -d ' '); ps -o pid=,pgid=,tpgid= -p $$",
        ]))
        .expect("spawn");
        let out = read_all(&p);
        let exit = p.wait().expect("wait");
        assert_eq!(exit.code, Some(0));
        // PATH, plus what sh sets itself (PWD, SHLVL, _): far fewer than an inherited env.
        let n: usize = out
            .lines()
            .find_map(|l| l.strip_prefix("env="))
            .and_then(|v| v.trim().parse().ok())
            .expect("env count");
        assert!(n <= 5, "env leaked: {n}\n{out}");
        let ids: Vec<&str> = out
            .lines()
            .find(|l| l.split_whitespace().count() == 3)
            .expect("ps line")
            .split_whitespace()
            .collect();
        // macOS ps has no `sid`; own group plus being the tty's foreground group shows
        // setsid and TIOCSCTTY both took effect.
        let pid = p.pid().to_string();
        assert_eq!(ids, vec![pid.as_str(), pid.as_str(), pid.as_str()], "{out}");
    }

    #[test]
    fn exit_watch_does_not_wait_for_a_job_that_holds_the_pty() {
        let started = std::time::Instant::now();
        let mut p =
            Pty::spawn(&spec(&["/bin/sh", "-c", "sleep 20 & echo $!; exit 3"])).expect("spawn");
        let mut line = [0u8; 64];
        let n = p
            .reader()
            .expect("reader")
            .read(&mut line)
            .expect("the pid");
        p.exit_watch().wait().expect("watch");
        assert_eq!(p.wait().expect("wait").code, Some(3), "the status is left");
        assert!(started.elapsed().as_secs() < 10);
        let job = String::from_utf8_lossy(&line[..n]).trim().to_owned();
        let _ = Command::new("kill").arg(job).status();
    }

    #[test]
    fn a_shell_at_its_prompt_runs_nothing() {
        let mut p =
            Pty::spawn(&spec(&["/bin/sh", "-c", "set -m; read a; sleep 20; :"])).expect("spawn");
        // On macOS a shell cannot exit before its output has been read.
        let mut out = p.reader().expect("reader");
        std::thread::spawn(move || io::copy(&mut out, &mut io::sink()));
        let started = std::time::Instant::now();
        assert!(!p.runs_something());
        p.write(b"go\n").expect("write");
        while !p.runs_something() {
            assert!(started.elapsed().as_secs() < 10, "sleep never came up");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        p.write(b"\x03").expect("ctrl-c");
        p.kill(libc::SIGKILL).expect("kill");
        p.wait().expect("wait");
        assert!(!p.runs_something());
    }

    #[test]
    fn reports_signal_and_size() {
        let mut p = Pty::spawn(&spec(&["/bin/sh", "-c", "stty size; sleep 30"])).expect("spawn");
        let mut r = p.reader().expect("reader");
        let mut buf = [0u8; 64];
        let n = r.read(&mut buf).expect("read");
        assert_eq!(String::from_utf8_lossy(&buf[..n]).trim(), "24 80");
        p.resize(100, 30).expect("resize");
        p.kill(libc::SIGTERM).expect("kill");
        let exit = p.wait().expect("wait");
        assert_eq!(exit.signal, Some(libc::SIGTERM));
        assert_eq!(exit.code, None);
    }
}
