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

    /// Working directory of the program in the foreground (what the user is looking at, e.g. the
    /// shell after `cd`), falling back to the pane's own process. New panes start there, as in
    /// tmux with `-c '#{pane_current_path}'`.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn cwd(&self) -> Option<PathBuf> {
        // SAFETY: tcgetpgrp on a descriptor we own; -1 on error.
        let fg = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        let own = i32::try_from(self.pid).ok()?;
        [fg, own]
            .into_iter()
            .filter(|p| *p > 0)
            .find_map(process_cwd)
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

#[cfg(target_os = "linux")]
fn process_cwd(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn process_cwd(pid: i32) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;

    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: the buffer is exactly one proc_vnodepathinfo; the kernel fills at most `size` bytes.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: proc_pidinfo filled the whole struct (checked above).
    let info = unsafe { info.assume_init() };
    let raw = info.pvi_cdir.vip_path.as_flattened();
    // SAFETY: c_char and u8 have the same size; the kernel NUL-terminates the path.
    let bytes = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), raw.len()) };
    let path = CStr::from_bytes_until_nul(bytes).ok()?;
    let path = std::ffi::OsStr::from_bytes(path.to_bytes());
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_cwd(_pid: i32) -> Option<PathBuf> {
    None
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
    fn cwd_follows_the_shell() {
        let dir = std::env::temp_dir().canonicalize().expect("tmp");
        let p = Pty::spawn(&PtySpec {
            cwd: Some(dir.clone()),
            ..spec(&["/bin/sh", "-c", "sleep 5"])
        })
        .expect("spawn");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut seen = None;
        while std::time::Instant::now() < deadline {
            seen = p.cwd();
            if seen.as_ref() == Some(&dir) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(seen, Some(dir));
        let _ = p.kill(libc::SIGKILL);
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
