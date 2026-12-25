//! Finding and starting Chrome (TECH_DESIGN §20.1). The only place that starts one.
//!
//! The installed Google Chrome is preferred (signed, usually allowed on managed machines); the
//! person's own profile is never used: each tree has its own under `<home>/browser/profiles/`.

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use captain_protocol::{CaptainError, ErrorCode};
use command_fds::{CommandFdExt, FdMapping};
use serde_json::json;
use tokio::net::unix::pipe;
use tokio::process::{Child, Command};

use super::cdp::{Cdp, Limits};

const MAC_APPS: [&str; 4] = [
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "Chromium.app/Contents/MacOS/Chromium",
    "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
];

const LINUX_NAMES: [&str; 4] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
];

fn not_found(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg).with_hint(
        "install Google Chrome, or set \"browser\": { \"chrome\": \"/path/to/chrome\" } in ~/.captain/config.json",
    )
}

/// The Chrome to start: the configured path, else the usual install places.
pub fn find(
    explicit: Option<&str>,
    path_var: Option<&str>,
    user_home: Option<&Path>,
) -> Result<PathBuf, CaptainError> {
    if let Some(p) = explicit.filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(not_found(format!(
                "browser.chrome {} does not exist",
                p.display()
            )))
        };
    }
    let mut dirs: Vec<PathBuf> = vec![PathBuf::from("/Applications")];
    if let Some(h) = user_home {
        dirs.push(h.join("Applications"));
    }
    for d in &dirs {
        for app in MAC_APPS {
            let p = d.join(app);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    for dir in path_var
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty())
    {
        for name in LINUX_NAMES {
            let p = Path::new(dir).join(name);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    Err(not_found("no Chrome found for the shared browser"))
}

/// Chrome's own settings for a fresh profile: nothing that would fill in the person's secrets or
/// ask questions (§20.4).
fn write_preferences(profile: &Path, downloads: &Path) -> std::io::Result<()> {
    let default = profile.join("Default");
    let file = default.join("Preferences");
    if file.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&default)?;
    let prefs = json!({
        "autofill": { "profile_enabled": false, "credit_card_enabled": false },
        "credentials_enable_service": false,
        "credentials_enable_autosignin": false,
        "profile": { "password_manager_enabled": false, "default_content_setting_values": { "notifications": 2 } },
        "download": { "prompt_for_download": false, "default_directory": downloads.display().to_string() },
        "browser": { "has_seen_welcome_page": true, "check_default_browser": false },
        "translate": { "enabled": false },
        // A page's `print()` opens a preview that no command can close: the tab stood still.
        "printing": { "enabled": false },
    });
    std::fs::write(file, prefs.to_string())
}

#[derive(Debug)]
pub struct Chrome {
    pub child: Child,
    pub pid: Option<u32>,
    pub cdp: Arc<Cdp>,
}

fn io_err(what: &str, e: &std::io::Error) -> CaptainError {
    CaptainError::new(
        ErrorCode::Internal,
        format!("starting the browser: {what}: {e}"),
    )
}

/// The marker every Chrome we start carries in its command line, so a daemon that crashed can
/// find the ones it left behind: the profiles directory of this Captain home.
#[must_use]
pub fn profile_marker(profiles_dir: &Path) -> String {
    format!("--user-data-dir={}", profiles_dir.display())
}

/// How to start one Chrome.
#[derive(Debug, Clone)]
pub struct Launch<'a> {
    pub exe: &'a Path,
    pub profile: &'a Path,
    pub downloads: &'a Path,
    pub headed: bool,
    pub log: &'a Path,
    /// Test builds only: `--host-resolver-rules`, so a test can name hosts that are not loopback.
    pub host_rules: Option<&'a str>,
}

pub fn launch(l: &Launch<'_>) -> Result<Chrome, CaptainError> {
    let Launch {
        exe,
        profile,
        downloads,
        headed,
        log,
        host_rules,
    } = *l;
    std::fs::create_dir_all(profile).map_err(|e| io_err("profile", &e))?;
    std::fs::create_dir_all(downloads).map_err(|e| io_err("downloads", &e))?;
    write_preferences(profile, downloads).map_err(|e| io_err("preferences", &e))?;
    // Chrome reads commands on fd 3 and writes answers on fd 4. std's pipes are close-on-exec,
    // so no other child (an agent) inherits them; the mapping below dups them for Chrome only.
    let (chrome_reads, we_write) = std::io::pipe().map_err(|e| io_err("pipe", &e))?;
    let (we_read, chrome_writes) = std::io::pipe().map_err(|e| io_err("pipe", &e))?;
    let mut args: Vec<String> = vec![
        format!("--user-data-dir={}", profile.display()),
        "--remote-debugging-pipe".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-component-extensions-with-background-pages".into(),
        "--disable-sync".into(),
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--disable-default-apps".into(),
        "--disable-domain-reliability".into(),
        "--disable-client-side-phishing-detection".into(),
        "--no-pings".into(),
        "--metrics-recording-only".into(),
        "--disable-features=Translate,AutofillServerCommunication,PasswordManagerOnboarding,MediaRouter".into(),
        "--disable-popup-blocking".into(),
        // Nobody looks at an agent's window, but the agent does: a page Chrome or macOS takes for
        // unseen gets hardly any CPU, and on a busy computer it answered nothing for 30 s.
        "--disable-renderer-backgrounding".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--disable-background-timer-throttling".into(),
        // No "page unresponsive" box for the person: the daemon stops such a page itself.
        "--disable-hang-monitor".into(),
        // No keychain prompt on macOS, no keyring on Linux: the profile's secrets stay in it.
        "--use-mock-keychain".into(),
        "--password-store=basic".into(),
        "--window-size=1280,800".into(),
    ];
    // Chrome refuses to run as root with its sandbox (containers, CI); never the case on a Mac.
    if nix::unistd::geteuid().is_root() {
        args.push("--no-sandbox".into());
    }
    if let Some(rules) = host_rules {
        args.push(format!("--host-resolver-rules={rules}"));
    }
    if headed {
        // A window at start would take the person's keyboard focus; `new_tab` opens it behind.
        args.push("--no-startup-window".into());
    } else {
        args.push("--headless=new".into());
        args.push("--hide-scrollbars".into());
        args.push("--mute-audio".into());
        args.push("about:blank".into());
    }
    let log_file = std::fs::File::create(log).map_err(|e| io_err("log", &e))?;
    let log_err = log_file.try_clone().map_err(|e| io_err("log", &e))?;
    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .process_group(0)
        .kill_on_drop(true);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CAPTAIN_") {
            cmd.env_remove(&k);
        }
    }
    cmd.fd_mappings(vec![
        FdMapping {
            parent_fd: OwnedFd::from(chrome_reads),
            child_fd: 3,
        },
        FdMapping {
            parent_fd: OwnedFd::from(chrome_writes),
            child_fd: 4,
        },
    ])
    .map_err(|e| {
        CaptainError::new(
            ErrorCode::Internal,
            format!("starting the browser: fds: {e}"),
        )
    })?;
    let child = cmd
        .spawn()
        .map_err(|e| io_err(&exe.display().to_string(), &e))?;
    // `cmd` still owns Chrome's ends; drop it so Chrome's exit closes the pipe for the reader.
    drop(cmd);
    let to_chrome =
        pipe::Sender::from_owned_fd(OwnedFd::from(we_write)).map_err(|e| io_err("pipe", &e))?;
    let from_chrome =
        pipe::Receiver::from_owned_fd(OwnedFd::from(we_read)).map_err(|e| io_err("pipe", &e))?;
    let pid = child.id();
    Ok(Chrome {
        child,
        pid,
        cdp: Cdp::start(to_chrome, from_chrome, Limits::default()),
    })
}

/// Chromes a crashed daemon of this home left running (their profile is under `profiles_dir`).
#[must_use]
pub fn leftovers(profiles_dir: &Path) -> Vec<i32> {
    let marker = profile_marker(profiles_dir);
    let Ok(out) = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,command="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(&marker) && l.contains("--remote-debugging-pipe"))
        .filter_map(|l| l.split_whitespace().next()?.parse::<i32>().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_path_must_exist() {
        let e = find(Some("/nope/chrome"), None, None);
        assert!(e.is_err());
    }

    #[test]
    fn finds_chrome_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("chromium");
        std::fs::write(&exe, "").unwrap();
        let found = find(
            None,
            Some(&dir.path().display().to_string()),
            Some(dir.path()),
        );
        // /Applications may hold a real Chrome on a Mac; either way something is found.
        assert!(found.is_ok());
    }

    #[test]
    fn fresh_profiles_turn_autofill_and_passwords_off() {
        let dir = tempfile::tempdir().unwrap();
        write_preferences(dir.path(), &dir.path().join("dl")).unwrap();
        let text = std::fs::read_to_string(dir.path().join("Default/Preferences")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["credentials_enable_service"], false);
        assert_eq!(v["autofill"]["profile_enabled"], false);
        assert_eq!(v["printing"]["enabled"], false);
        // An existing profile is left alone.
        std::fs::write(dir.path().join("Default/Preferences"), "{}").unwrap();
        write_preferences(dir.path(), &dir.path().join("dl")).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Default/Preferences")).unwrap(),
            "{}"
        );
    }
}
