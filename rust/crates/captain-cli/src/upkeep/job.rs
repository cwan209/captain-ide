//! Whose launchd job a label is. The label comes from the name of the Captain home's folder, so two
//! homes that end in the same name (`/a/.captain`, `/b/.captain`) share one. Installing, stopping
//! or uninstalling one of them used to stop the other's daemon.

use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

use super::launchd::plist_env_value;

/// The Captain home in `launchctl print`'s answer (`CAPTAIN_HOME => /u/.captain`).
fn home_of_job(print: &str) -> Option<PathBuf> {
    print
        .lines()
        .find_map(|l| l.trim().strip_prefix("CAPTAIN_HOME => "))
        .map(PathBuf::from)
}

/// The other Captain home that has this label, loaded in launchd or only in its plist file. A job
/// or a plist that names no home is not ours to judge: `None`, as before.
#[must_use]
pub fn other_home(home: &Path, print: &str, plist: &str) -> Option<PathBuf> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let in_file = plist_env_value(plist, "CAPTAIN_HOME").map(PathBuf::from);
    home_of_job(print)
        .into_iter()
        .chain(in_file)
        .find(|other| real(other) != real(home))
}

/// launchctl's words. Captain.app looks for them in the answer to `capi daemon start`, and then runs
/// a daemon itself (captain-desktop `store/start.rs`).
pub const NO_SERVICE: &str = "Could not find service";

#[must_use]
pub fn refuse(label: &str, other: &Path) -> CaptainError {
    CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "{NO_SERVICE} of this Captain home: {label} is the one of {}; nothing was changed",
            other.display()
        ),
    )
    .with_hint(
        "launchd tells homes apart by the name of their folder: give this one another name, or run its daemon in a terminal: capi daemon run",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRINT: &str = "gui/501/dev.captain.daemon = {\n\tpath = /u/Library/LaunchAgents/x.plist\n\tenvironment = {\n\t\tCAPTAIN_HOME => /u/my homes/.captain\n\t\tPATH => /bin\n\t}\n\tpid = 7\n}\n";

    #[test]
    fn a_job_of_another_home_with_the_same_folder_name_is_seen() {
        let ours = Path::new("/u/my homes/.captain");
        assert_eq!(other_home(ours, PRINT, ""), None);
        assert_eq!(
            other_home(Path::new("/tmp/test/.captain"), PRINT, "").as_deref(),
            Some(ours)
        );
        assert_eq!(other_home(ours, "Could not find service", ""), None);
    }

    #[test]
    fn a_plist_that_is_not_loaded_counts_too() {
        let plist = "<key>CAPTAIN_HOME</key>\n      <string>/a/.captain</string>";
        assert_eq!(other_home(Path::new("/a/.captain"), "", plist), None);
        assert!(other_home(Path::new("/b/.captain"), "", plist).is_some());
    }

    #[test]
    fn the_app_still_understands_that_there_is_nothing_to_start() {
        let e = refuse("dev.captain.daemon", Path::new("/u/.captain"));
        assert!(e.to_string().contains("Could not find service"), "{e}");
    }

    #[test]
    fn one_home_by_two_paths_is_one_home() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".captain")).unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("link")).unwrap();
        let print = format!("CAPTAIN_HOME => {}/link/.captain", d.path().display());
        assert_eq!(other_home(&d.path().join(".captain"), &print, ""), None);
    }
}
