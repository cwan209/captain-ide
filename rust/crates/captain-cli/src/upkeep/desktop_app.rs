//! Captain.app, the macOS desktop client that install.sh moves into `~/Applications`
//! (rust/crates/captain-desktop/bundle). Doctor checks that it is there and is the same build as the
//! daemon; uninstall removes it, but only when it is ours: Captain's bundle id and a build hash this
//! Captain home installed. Another home's app (a second install with its own `CAPTAIN_HOME`) stays.

use std::path::{Path, PathBuf};

use super::Env;
use super::checks::{Check, CheckStatus};
use super::layout::InstallLayout;

pub const BUNDLE_ID: &str = "dev.captain.desktop";
/// What `package.sh --test-app` builds, so that a test's app shares no macOS permission with the real one.
const TEST_BUNDLE_ID: &str = "dev.captain.desktop.test";

/// `$CAPTAIN_APPS_DIR/Captain.app`, else `~/Applications/Captain.app`, as install.sh picks it.
#[must_use]
pub fn app_path(env: &Env) -> PathBuf {
    let dir = env
        .get("CAPTAIN_APPS_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(
            || {
                env.get("HOME")
                    .map_or_else(|| PathBuf::from("/"), PathBuf::from)
                    .join("Applications")
            },
            PathBuf::from,
        );
    dir.join("Quoll.app")
}

/// Where the app was until 12/24. install.sh leaves a hidden link to the new one there; a real app
/// is a second Quoll (an older version was installed over a newer one).
#[must_use]
pub fn old_app_path(app: &Path) -> PathBuf {
    app.with_file_name("Captain.app")
}

/// The string value of `key` in an XML Info.plist. Ours comes from Info.plist.in, one `<key>` with
/// its `<string>` on the next line; a binary plist (someone else's app) gives `None`.
#[must_use]
pub fn plist_string(plist: &str, key: &str) -> Option<String> {
    let at = plist.find(&format!("<key>{key}</key>"))?;
    let rest = &plist[at..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    let next_key = rest["<key>".len()..]
        .find("<key>")
        .map(|i| i + "<key>".len());
    if next_key.is_some_and(|k| k < start) {
        return None;
    }
    Some(rest[start..start + end].trim().to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub bundle_id: Option<String>,
    pub build_hash: Option<String>,
}

impl AppInfo {
    fn is_captain(&self) -> bool {
        matches!(self.bundle_id.as_deref(), Some(BUNDLE_ID | TEST_BUNDLE_ID))
    }
}

#[must_use]
pub fn read_app(app: &Path) -> Option<AppInfo> {
    let text = std::fs::read_to_string(app.join("Contents").join("Info.plist")).ok()?;
    Some(AppInfo {
        bundle_id: plist_string(&text, "CFBundleIdentifier"),
        build_hash: plist_string(&text, "CaptainBuildHash"),
    })
}

/// Ours: Captain's bundle id, and its build hash is one of this home's installed builds.
#[must_use]
pub fn is_our_app(app: &Path, l: &InstallLayout) -> bool {
    let Some(info) = read_app(app) else {
        return false;
    };
    let ours = info.is_captain();
    let Some(hash) = info
        .build_hash
        .filter(|h| !h.is_empty() && !h.contains('/'))
    else {
        return false;
    };
    ours && l.daemon_dir.join(&hash).is_dir()
}

/// Doctor's `desktop-app` row (macOS installs only; a checkout has no installed build to match).
#[must_use]
pub fn app_check(app: &Path, installed_hash: Option<&str>) -> Option<Check> {
    let hash = installed_hash?;
    let fix = "reinstall: sh install.sh (it puts Quoll.app in ~/Applications)";
    let shown = app.display();
    let Some(info) = read_app(app) else {
        let msg = format!("{shown} is not installed (the desktop app; capi works without it)");
        return Some(Check::new("desktop-app", CheckStatus::Warn, msg).fix(fix));
    };
    if !info.is_captain() {
        let msg = format!("{shown} is not Quoll's desktop app");
        return Some(Check::new("desktop-app", CheckStatus::Warn, msg));
    }
    let old = old_app_path(app);
    if !old.is_symlink() && read_app(&old).is_some_and(|i| i.is_captain()) {
        let msg = format!("{} is an older copy of {shown}", old.display());
        return Some(Check::new("desktop-app", CheckStatus::Warn, msg).fix(fix));
    }
    Some(match info.build_hash.as_deref() {
        Some(h) if h == hash => Check::new(
            "desktop-app",
            CheckStatus::Ok,
            format!("{shown} (build {h})"),
        ),
        other => Check::new(
            "desktop-app",
            CheckStatus::Warn,
            format!(
                "{shown} is build {}, the daemon is build {hash}",
                other.unwrap_or("unknown")
            ),
        )
        .fix(fix),
    })
}

#[cfg(test)]
mod tests;
