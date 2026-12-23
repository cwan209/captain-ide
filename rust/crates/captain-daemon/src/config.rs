//! Where everything lives and the knobs read from the environment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

/// The runtime's own settings. Domains read their knobs with [`DaemonConfig::var`],
/// [`DaemonConfig::flag`] and [`DaemonConfig::seconds`] so every variable keeps its TS meaning.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub home: PathBuf,
    pub socket_path: PathBuf,
    pub runs_dir: PathBuf,
    pub worktrees_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub spool_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub user_key_path: PathBuf,
    pub epoch_path: PathBuf,
    pub db_path: PathBuf,
    pub build_hash: String,
    /// `CAPTAIN_TEST=1`: test-only methods answer and features that act on their own are off.
    pub test: bool,
    /// Browser shell port; `None` is off (off by default in test mode).
    pub web_port: Option<u16>,
    /// The built browser UI: `CAPTAIN_UI_DIR`, else `ui/` beside the binary or beside its `bin/`
    /// (an installed build), else the repo's
    /// `packages/ui/dist-web` when the binary runs from `rust/target/*/`.
    pub ui_dir: PathBuf,
    pub default_model: String,
    pub captain_model: String,
    env: BTreeMap<String, String>,
}

impl DaemonConfig {
    pub fn from_env() -> Result<Self, CaptainError> {
        let cwd = std::env::current_dir().map_err(|e| {
            CaptainError::new(ErrorCode::Internal, format!("current directory: {e}"))
        })?;
        Self::from_vars(crate::domains::proc::host_env(), &cwd)
    }

    /// Build from explicit variables (tests); relative paths resolve against `cwd`.
    pub fn from_vars(
        vars: impl IntoIterator<Item = (String, String)>,
        cwd: &Path,
    ) -> Result<Self, CaptainError> {
        let env: BTreeMap<String, String> = vars.into_iter().collect();
        let get = |k: &str| env.get(k).map(String::as_str);
        let test = get("CAPTAIN_TEST") == Some("1");
        // Empty counts as not set: Captain's data and key went into the current directory, which was
        // then closed to everybody else.
        let home = if let Some(h) = get("CAPTAIN_HOME").filter(|h| !h.is_empty()) {
            cwd.join(h)
        } else {
            let user_home = get("HOME").filter(|h| !h.is_empty()).ok_or_else(|| {
                CaptainError::new(ErrorCode::Usage, "neither CAPTAIN_HOME nor HOME is set")
            })?;
            let dir = if get("CAPTAIN_DEV") == Some("1") {
                ".captain-dev"
            } else {
                ".captain"
            };
            Path::new(user_home).join(dir)
        };
        let web_port = match get("CAPTAIN_WEB_PORT") {
            Some("off") => None,
            Some(raw) => Some(raw.parse::<u16>().map_err(|_| {
                CaptainError::new(ErrorCode::Usage, format!("bad CAPTAIN_WEB_PORT {raw}"))
            })?),
            None if test => None,
            // A dev daemon runs beside the real one.
            None if home.ends_with(".captain") => Some(4797),
            None => Some(4798),
        };
        let ui_dir = get("CAPTAIN_UI_DIR").map_or_else(default_ui_dir, |d| cwd.join(d));
        let default_model = get("CAPTAIN_DEFAULT_MODEL").unwrap_or("opus").to_owned();
        let captain_model =
            get("CAPTAIN_CAPTAIN_MODEL").map_or_else(|| default_model.clone(), str::to_owned);
        Ok(Self {
            socket_path: home.join("captaind.sock"),
            runs_dir: home.join("runs"),
            worktrees_dir: home.join("worktrees"),
            backups_dir: home.join("backups"),
            spool_dir: home.join("spool"),
            logs_dir: home.join("logs"),
            user_key_path: home.join("user.key"),
            epoch_path: home.join("daemon.epoch"),
            db_path: home.join("captain.db"),
            build_hash: get("CAPTAIN_BUILD_HASH")
                .unwrap_or(COMPILED_BUILD_HASH)
                .to_owned(),
            test,
            web_port,
            ui_dir,
            default_model,
            captain_model,
            home,
            env,
        })
    }

    /// Every variable the daemon started with (agents get an allowlisted part of it).
    #[must_use]
    pub fn vars(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    #[must_use]
    pub fn var(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str)
    }

    /// The TS convention for features that act on their own: on in production unless `=0`, off in
    /// test mode unless `=1`, so a black-box test opts in to exactly what it exercises.
    #[must_use]
    pub fn flag(&self, name: &str) -> bool {
        if self.test {
            self.var(name) == Some("1")
        } else {
            self.var(name) != Some("0")
        }
    }

    /// A positive number of seconds (fractions allowed), else `fallback`.
    #[must_use]
    pub fn seconds(&self, name: &str, fallback: f64) -> f64 {
        self.var(name)
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(fallback)
    }

    /// A test-only override in milliseconds (`CAPTAIN_TEST_*_MS`), honoured only in test mode.
    #[must_use]
    pub fn test_ms(&self, name: &str) -> Option<u64> {
        if !self.test {
            return None;
        }
        self.var(name).and_then(|raw| raw.parse().ok())
    }
}

/// `CAPTAIN_BUILD_HASH` at compile time (the release build sets it), else `dev`.
const COMPILED_BUILD_HASH: &str = match option_env!("CAPTAIN_BUILD_HASH") {
    Some(h) => h,
    None => "dev",
};

pub(crate) fn default_ui_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let beside = exe_dir.join("ui");
    if beside.is_dir() {
        return beside;
    }
    // An installed build: `<build>/bin/capi` with the UI in `<build>/ui` (build-rust.ts).
    if let Some(build_ui) = exe_dir.parent().map(|d| d.join("ui"))
        && build_ui.is_dir()
    {
        return build_ui;
    }
    exe_dir
        .ancestors()
        .map(|a| a.join("packages/ui/dist-web"))
        .find(|d| d.is_dir())
        .unwrap_or(beside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(vars: &[(&str, &str)]) -> DaemonConfig {
        DaemonConfig::from_vars(
            vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
            Path::new("/work"),
        )
        .unwrap()
    }

    #[test]
    fn home_and_paths() {
        let c = cfg(&[("HOME", "/Users/l")]);
        assert_eq!(c.home, Path::new("/Users/l/.captain"));
        assert_eq!(c.socket_path, Path::new("/Users/l/.captain/captaind.sock"));
        assert_eq!(c.web_port, Some(4797));
        let c = cfg(&[("HOME", "/Users/l"), ("CAPTAIN_DEV", "1")]);
        assert_eq!(c.web_port, Some(4798));
        let c = cfg(&[("CAPTAIN_HOME", "rel"), ("CAPTAIN_TEST", "1")]);
        assert_eq!(c.home, Path::new("/work/rel"));
        assert_eq!(c.web_port, None);
        let c = cfg(&[("HOME", "/Users/l"), ("CAPTAIN_HOME", "")]);
        assert_eq!(c.home, Path::new("/Users/l/.captain"));
        assert!(DaemonConfig::from_vars(Vec::new(), Path::new("/")).is_err());
        let empty = [("HOME", ""), ("CAPTAIN_HOME", "")].map(|(k, v)| (k.into(), v.into()));
        assert!(DaemonConfig::from_vars(empty, Path::new("/")).is_err());
    }

    #[test]
    fn flags_follow_ts_convention() {
        let prod = cfg(&[("HOME", "/h"), ("CAPTAIN_AUTO_PR", "0")]);
        assert!(!prod.flag("CAPTAIN_AUTO_PR"));
        assert!(prod.flag("CAPTAIN_AUTO_VERIFY"));
        let test = cfg(&[
            ("HOME", "/h"),
            ("CAPTAIN_TEST", "1"),
            ("CAPTAIN_AUTO_PR", "1"),
        ]);
        assert!(test.flag("CAPTAIN_AUTO_PR"));
        assert!(!test.flag("CAPTAIN_AUTO_VERIFY"));
        assert!(
            (cfg(&[("HOME", "/h"), ("X", "-3")]).seconds("X", 60.0) - 60.0).abs() < f64::EPSILON
        );
        let bad = [("HOME", "/h"), ("CAPTAIN_WEB_PORT", "x")];
        let bad = bad.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
        assert!(DaemonConfig::from_vars(bad, Path::new("/")).is_err());
    }
}
