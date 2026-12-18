//! Standalone `capi-mux` for milestone A and the R0 spike; the daemon links the library later.

use std::io::Write as _;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use captain_mux::{client, server};

const USAGE: &str = "usage: capi-mux [--socket PATH] [attach] [-- CMD ARGS...]
       capi-mux [--socket PATH] server
       capi-mux [--socket PATH] kill-server";

fn main() -> ExitCode {
    match real_main() {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "capi-mux: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[allow(unsafe_code)]
fn real_main() -> anyhow::Result<ExitCode> {
    let mut args = std::env::args().skip(1).peekable();
    let mut socket = server::default_socket();
    let mut verb = String::from("attach");
    let mut first_cmd = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => {
                socket = PathBuf::from(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--socket needs a path"))?,
                );
            }
            "--" => {
                first_cmd.extend(args.by_ref());
            }
            "attach" | "server" | "kill-server" => verb = a,
            "-h" | "--help" => {
                let _ = writeln!(std::io::stdout(), "{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            other => anyhow::bail!("unknown argument {other}\n{USAGE}"),
        }
    }
    match verb.as_str() {
        "server" => {
            server::run(&socket)?;
            Ok(ExitCode::SUCCESS)
        }
        "kill-server" => {
            // The server exits when its last pane closes; killing it means removing its process.
            match std::fs::read_to_string(pid_path(&socket)) {
                Ok(pid) => {
                    let pid: i32 = pid.trim().parse()?;
                    // SAFETY: kill(2) with a pid we wrote ourselves; failure is reported via the return value.
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                    Ok(ExitCode::SUCCESS)
                }
                Err(_) => anyhow::bail!("no server for {}", socket.display()),
            }
        }
        _ => {
            if server::connect(&socket).is_err() {
                start_server(&socket)?;
            }
            let reason = client::attach(&socket, first_cmd, None)?;
            let _ = writeln!(std::io::stdout(), "[capi-mux: {reason}]");
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn pid_path(socket: &std::path::Path) -> PathBuf {
    socket.with_extension("pid")
}

#[allow(unsafe_code)]
fn start_server(socket: &std::path::Path) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let log = socket.with_extension("log");
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let err = std::fs::File::create(&log)?;
    let mut cmd = Command::new(exe);
    cmd.arg("--socket")
        .arg(socket)
        .arg("server")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err));
    // SAFETY: setsid is async-signal-safe; it detaches the server from the client's terminal
    // so closing the terminal window does not take the panes with it.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    std::fs::write(pid_path(socket), child.id().to_string())?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if server::connect(socket).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("server did not start; see {}", log.display())
}
