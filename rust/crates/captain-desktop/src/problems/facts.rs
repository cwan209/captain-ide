//! What a report notes by itself: when, and which app on which macOS.

use std::path::Path;
use std::process::Command;

/// What `now` and `system` answer in a screenshot run: a picture with the real clock in it never
/// matches its baseline.
#[cfg(feature = "driver")]
static PINNED: std::sync::OnceLock<(&str, &str)> = std::sync::OnceLock::new();

#[cfg(feature = "driver")]
pub fn pin(now: &'static str, system: &'static str) {
    let _ = PINNED.set((now, system));
}

/// Local time as `2026-12-22 09:41`. Asked of `date`, which knows the time zone.
#[must_use]
pub fn now() -> String {
    #[cfg(feature = "driver")]
    if let Some((now, _)) = PINNED.get() {
        return (*now).to_owned();
    }
    Command::new("/bin/date")
        .arg("+%Y-%m-%d %H:%M")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// The version in the app bundle this binary runs from, else its build hash (`dev` built by hand).
#[must_use]
pub fn app_version() -> String {
    let short = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let plist = exe.parent()?.parent()?.join("Info.plist");
            plist_text(&plist, "CFBundleShortVersionString")
        })
        // Bundles built without a release tag.
        .filter(|v| v != "0.0.0");
    let build: String = captain_client::env::COMPILED_BUILD_HASH
        .chars()
        .take(8)
        .collect();
    match short {
        Some(v) => format!("Captain v{v} ({build})"),
        None => format!("Captain {build}"),
    }
}

#[must_use]
pub fn system() -> String {
    #[cfg(feature = "driver")]
    if let Some((_, system)) = PINNED.get() {
        return (*system).to_owned();
    }
    plist_text(
        Path::new("/System/Library/CoreServices/SystemVersion.plist"),
        "ProductVersion",
    )
    .map_or_else(|| std::env::consts::OS.to_owned(), |v| format!("macOS {v}"))
}

/// A string value of an XML property list.
fn plist_text(file: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let (_, after) = text.split_once(&format!("<key>{key}</key>"))?;
    let (_, value) = after.split_once("<string>")?;
    Some(value.split_once("</string>")?.0.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_property_list_value() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("Info.plist");
        let text = "<dict>\n<key>A</key>\n<string>1</string>\n<key>B</key>\n<string>27.2</string>";
        std::fs::write(&f, text).unwrap();
        assert_eq!(plist_text(&f, "B").as_deref(), Some("27.2"));
        assert_eq!(plist_text(&f, "C"), None);
    }

    #[test]
    fn the_time_is_to_the_minute() {
        assert_eq!(now().len(), "2026-12-22 09:41".len());
    }
}
