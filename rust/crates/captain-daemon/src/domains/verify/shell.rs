//! The workspace's `verify.commands` (§4.10, §15): commands the person wrote in config.json, run by
//! the daemon in a task's worktree (§22.5: the daemon runs only what the person configured).
//!
//! The command is the person's, but what it runs is not: `pnpm test`, `cargo test` and `make`
//! execute package.json scripts, build.rs files and Makefiles the worker wrote. So a verify command
//! runs in the worker's sandbox (§22.2): the same Seatbelt filesystem rules on macOS, and the
//! agents' environment allowlist everywhere, never the daemon's own environment with its tokens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_adapters::SandboxSpec;
use captain_adapters::claude_code::launch::ENV_ALLOWLIST;
use captain_adapters::claude_code::sandbox::seatbelt_profile;
use captain_protocol::network_env::network_env;
use tokio::sync::watch;

use super::plain::plain;
use crate::domains::proc::{self, Said, Spec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub command: String,
    pub ok: bool,
    /// Tail of stdout and stderr.
    pub output: String,
}

pub const OUTPUT_TAIL: usize = 3000;

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// What a verify command sees: its environment, and the Seatbelt profile that confines it.
#[derive(Debug, Clone, Default)]
pub struct Jail {
    pub env: BTreeMap<String, String>,
    /// `None` where the worker has no sandbox either (`agents.workerLimits`, `CAPTAIN_SANDBOX=0`).
    pub profile: Option<String>,
}

/// Where the sandbox draws its lines for one verification.
#[derive(Debug, Clone)]
pub struct JailPaths {
    pub captain_home: PathBuf,
    pub socket_path: PathBuf,
    /// The repository's common git directory: a test that commits writes there, as a worker does.
    pub git_common_dir: Option<String>,
    pub cwd: PathBuf,
    pub tmp_dirs: Vec<String>,
}

/// The agents' allowlist (HOME, PATH, TMPDIR, LANG…) and the way to the network: no `CAPTAIN_*` token, no user key, no
/// variable that points a tool at a credential the daemon happens to hold.
#[must_use]
pub fn verify_env(host: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    ENV_ALLOWLIST
        .iter()
        .filter_map(|k| {
            host.get(*k)
                .filter(|v| !v.is_empty())
                .map(|v| ((*k).to_owned(), v.clone()))
        })
        .chain(network_env(host))
        .collect()
}

/// Seatbelt compares resolved paths (`/private/tmp`, not `/tmp`); a path that does not exist yet
/// is kept as given.
fn canonical(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string()
}

/// The temporary directories a sandboxed command may write, as Claude's sandbox allows them.
#[must_use]
pub fn tmp_dirs(host: &BTreeMap<String, String>) -> Vec<String> {
    let mut dirs = vec![canonical(Path::new("/tmp"))];
    if let Some(t) = host.get("TMPDIR").filter(|t| !t.is_empty()) {
        dirs.push(canonical(Path::new(t)));
    }
    dirs.dedup();
    dirs
}

impl Jail {
    /// `paths` is `None` to run without the sandbox.
    #[must_use]
    pub fn new(host: &BTreeMap<String, String>, paths: Option<&JailPaths>) -> Self {
        let profile = paths.map(|p| {
            let spec = SandboxSpec {
                captain_home: canonical(&p.captain_home),
                socket_path: p.socket_path.display().to_string(),
                user_home: host
                    .get("HOME")
                    .map(|h| canonical(Path::new(h)))
                    .unwrap_or_default(),
                claude_config_dir: host
                    .get("CLAUDE_CONFIG_DIR")
                    .filter(|d| !d.is_empty())
                    .map(|d| canonical(Path::new(d))),
                git_common_dir: p.git_common_dir.as_deref().map(|g| canonical(Path::new(g))),
                push_dirs: None,
                // Seatbelt here confines files only; network stays open (see seatbelt_profile).
                allowed_domains: Vec::new(),
                secret_files: None,
                allow_escape: None,
                auto_allow: None,
                read_only_dirs: None,
                allow_local_binding: None,
                ssh_agent_socket: None,
                confine: None,
                tmp_dir: None,
            };
            seatbelt_profile(&spec, &canonical(&p.cwd), &p.tmp_dirs)
        });
        Self {
            env: verify_env(host),
            profile,
        }
    }
}

/// The program and arguments that run `script` in the jail. The command goes in as an argument of
/// `sh -c`, never into the profile's text.
#[cfg(target_os = "macos")]
fn invocation(script: String, jail: &Jail) -> Result<(&'static str, Vec<String>), String> {
    let Some(profile) = &jail.profile else {
        return Ok(("/bin/sh", vec!["-c".into(), script]));
    };
    // Running it unsandboxed instead would be the escape this exists to close.
    if !Path::new(SANDBOX_EXEC).is_file() {
        return Err(format!(
            "{SANDBOX_EXEC} not found: verify commands run only inside the worker sandbox"
        ));
    }
    Ok((
        SANDBOX_EXEC,
        vec![
            "-p".into(),
            profile.clone(),
            "/bin/sh".into(),
            "-c".into(),
            script,
        ],
    ))
}

/// No Seatbelt off macOS; Linux is for development and CI only, where the scrubbed environment is
/// all a verify command loses.
#[cfg(not(target_os = "macos"))]
#[allow(clippy::unnecessary_wraps)] // the macOS signature: there a missing sandbox-exec fails
fn invocation(script: String, jail: &Jail) -> Result<(&'static str, Vec<String>), String> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    if jail.profile.is_some() {
        WARNED.call_once(|| {
            tracing::warn!(
                "no Seatbelt on this platform: verify commands run without a filesystem sandbox"
            );
        });
    }
    Ok(("/bin/sh", vec!["-c".into(), script]))
}

/// A command that ended is judged then, also when a server it started still holds its output: it
/// was waited for until the timeout, and passed tests counted as failed (LD75, 12/24).
const LINGER: Duration = Duration::from_secs(2);

pub async fn shell_command(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    jail: &Jail,
) -> CommandResult {
    heard_command(command, cwd, timeout, jail, None, None).await
}

/// The same, with the output collected in `said` as it comes.
pub async fn heard_command(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    jail: &Jail,
    said: Option<&Said>,
    pid: Option<&watch::Sender<i32>>,
) -> CommandResult {
    // stderr joins stdout so the tail keeps their order.
    let (program, args) = match invocation(format!("exec 2>&1; {command}"), jail) {
        Ok(i) => i,
        Err(why) => {
            return CommandResult {
                command: command.to_owned(),
                ok: false,
                output: why,
            };
        }
    };
    let out = proc::run(Spec {
        program,
        args,
        cwd: Some(cwd),
        env: jail.env.clone(),
        stdin: None,
        timeout,
        tail: OUTPUT_TAIL,
        linger: Some(LINGER),
        said,
        pid,
        ..Spec::default()
    })
    .await;
    // A silent failure (`test -f x`) would otherwise reach the person as an empty body.
    let why = if out.timed_out {
        format!("\n(timed out after {} s)", timeout.as_secs())
    } else if out.code == 0 && out.left_running {
        "\n(it left something running, which was stopped)".to_owned()
    } else if out.code == 0 {
        String::new()
    } else if out.code == proc::NOT_STARTED && !out.stderr.is_empty() {
        format!("\n{}", out.stderr)
    } else {
        format!("\n(exit code {})", out.code)
    };
    CommandResult {
        command: command.to_owned(),
        ok: out.code == 0 && !out.timed_out,
        output: format!("{}{why}", plain(&out.stdout)).trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use captain_protocol::network_env::NETWORK_ENV;

    use super::*;

    fn host(home: &Path) -> BTreeMap<String, String> {
        let mut h = proc::host_env();
        h.insert("HOME".into(), home.display().to_string());
        h.insert("CAPTAIN_RUN_TOKEN".into(), "secret-run-token".into());
        h.insert("CAPTAIN_USER_KEY".into(), "secret-user-key".into());
        h
    }

    fn paths(captain_home: &Path, cwd: &Path) -> JailPaths {
        JailPaths {
            captain_home: captain_home.to_path_buf(),
            socket_path: captain_home.join("captaind.sock"),
            git_common_dir: None,
            cwd: cwd.to_path_buf(),
            // Not the system's: the test's own temporary directories live there.
            tmp_dirs: Vec::new(),
        }
    }

    #[tokio::test]
    async fn ok_and_failures_say_why() {
        let d = tempfile::tempdir().unwrap();
        let jail = Jail::new(&proc::host_env(), None);
        let ok = shell_command(
            "echo hi; echo err >&2",
            d.path(),
            Duration::from_secs(5),
            &jail,
        )
        .await;
        assert!(ok.ok);
        assert_eq!(ok.output, "hi\nerr");
        let silent = shell_command("test -f nope", d.path(), Duration::from_secs(5), &jail).await;
        assert!(!silent.ok);
        assert_eq!(silent.output, "(exit code 1)");
        let slow = shell_command("sleep 10", d.path(), Duration::from_millis(200), &jail).await;
        assert!(!slow.ok);
        assert!(slow.output.contains("timed out"));
    }

    #[test]
    fn env_is_the_agents_allowlist() {
        let d = tempfile::tempdir().unwrap();
        let env = verify_env(&host(d.path()));
        assert!(!env.contains_key("CAPTAIN_RUN_TOKEN"));
        assert!(!env.contains_key("CAPTAIN_USER_KEY"));
        assert!(
            env.keys().all(|k| {
                ENV_ALLOWLIST.contains(&k.as_str()) || NETWORK_ENV.contains(&k.as_str())
            })
        );
        assert_eq!(
            env.get("HOME").map(String::as_str),
            d.path().to_str(),
            "HOME is kept"
        );
    }

    #[tokio::test]
    async fn command_sees_no_captain_token() {
        let d = tempfile::tempdir().unwrap();
        let wt = d.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let jail = Jail::new(&host(d.path()), Some(&paths(d.path(), &wt)));
        let r = shell_command(
            "env; test -z \"$CAPTAIN_RUN_TOKEN\"",
            &wt,
            Duration::from_secs(10),
            &jail,
        )
        .await;
        assert!(r.ok, "{}", r.output);
        assert!(!r.output.contains("secret-run-token"));
        assert!(!r.output.contains("secret-user-key"));
    }

    #[test]
    fn profile_follows_the_worker_rules() {
        let d = tempfile::tempdir().unwrap();
        let wt = d.path().join("worktrees").join("app-t1");
        std::fs::create_dir_all(&wt).unwrap();
        let jail = Jail::new(&host(d.path()), Some(&paths(d.path(), &wt)));
        let profile = jail.profile.unwrap_or_default();
        let home = canonical(d.path());
        for p in [
            format!("{home}/worktrees/app-t1"),
            format!("{home}/user.key"),
            format!("{home}/runs"),
        ] {
            assert!(profile.contains(&format!("(subpath \"{p}\")")), "{p}");
        }
    }

    /// Seatbelt itself, on the platform that has it (the CI `rust` job runs on macos-latest).
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn seatbelt_confines_writes_and_secrets() {
        let d = tempfile::tempdir().unwrap();
        let captain_home = d.path().join("captain");
        let user_home = d.path().join("home");
        let wt = captain_home.join("worktrees").join("app-t1");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&user_home).unwrap();
        std::fs::write(captain_home.join("user.key"), "secret-user-key").unwrap();
        std::fs::create_dir_all(captain_home.join("runs").join("r1")).unwrap();
        std::fs::write(captain_home.join("runs/r1/mcp.json"), "run-token").unwrap();
        let jail = Jail::new(&host(&user_home), Some(&paths(&captain_home, &wt)));
        let t = Duration::from_secs(20);

        let inside = shell_command("echo ok > inside-marker", &wt, t, &jail).await;
        assert!(inside.ok, "{}", inside.output);
        assert!(wt.join("inside-marker").exists());

        let escape = shell_command("echo x > \"$HOME/escape-marker\"", &wt, t, &jail).await;
        assert!(!escape.ok, "{}", escape.output);
        assert!(!user_home.join("escape-marker").exists());

        let key = shell_command("cat ../../user.key", &wt, t, &jail).await;
        assert!(!key.ok, "{}", key.output);
        assert!(!key.output.contains("secret-user-key"));

        let runs = shell_command("cat ../../runs/r1/mcp.json", &wt, t, &jail).await;
        assert!(!runs.ok, "{}", runs.output);
        assert!(!runs.output.contains("run-token"));

        let db = shell_command("echo x > ../../captain.db", &wt, t, &jail).await;
        assert!(!db.ok, "{}", db.output);
    }

    /// A test that a worker wrote must not read what the person types in a terminal of theirs, nor
    /// write on its screen, and must still be able to make a pty of its own.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn seatbelt_keeps_other_terminals_closed() {
        use std::io::Read;

        let d = tempfile::tempdir().unwrap();
        let wt = d.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let jail = Jail::new(
            &host(d.path()),
            Some(&paths(&d.path().join("captain"), &wt)),
        );
        let t = Duration::from_secs(20);

        let mut theirs = captain_mux::pty::Pty::spawn(&captain_mux::pty::PtySpec {
            argv: ["/bin/sh", "-c", "tty; exec sleep 60"]
                .map(str::to_owned)
                .into(),
            cwd: None,
            env: captain_mux::pty::Env::Inherit(Vec::new()),
            cols: 80,
            rows: 24,
        })
        .unwrap();
        let mut buf = [0u8; 256];
        let n = theirs.reader().unwrap().read(&mut buf).unwrap();
        let tty = String::from_utf8_lossy(&buf[..n]).trim().to_owned();
        assert!(tty.starts_with("/dev/ttys"), "{tty}");

        for cmd in [format!(": < {tty}"), format!(": > {tty}")] {
            let r = shell_command(&cmd, &wt, t, &jail).await;
            assert!(!r.ok, "{cmd}: {}", r.output);
            assert!(r.output.contains("not permitted"), "{}", r.output);
        }
        theirs.kill(9).unwrap();
        theirs.wait().unwrap();

        let own = shell_command("script -q /dev/null echo own-pty", &wt, t, &jail).await;
        assert!(own.output.contains("own-pty"), "{}", own.output);
    }
}
