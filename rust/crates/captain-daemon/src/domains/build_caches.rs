//! Where build tools and package managers keep what they made or fetched, outside every repository.
//! A build that cannot write there fails inside the sandbox, and each retry outside it was a card
//! for a command that changes nothing else (Luke 12/22: "Too noisy").
//!
//! Only the cached data, never a directory of programs (`~/.cargo/bin`, `~/go/bin`, `~/.npm/_npx`)
//! or of settings: a file there would run, or change how things run, in the person's own terminal.
//! pnpm is not here for that reason: it uses its store only when it may write the folder above, where
//! its global programs are. Shut out, it keeps a store in the project, and the build still works.
//! Agents get no variable that moves a cache (`GOCACHE`, `CARGO_HOME`), so these are the places.

use std::path::Path;

/// Told to a worker that runs in the sandbox. Without it, one that expects a build to be blocked asks
/// to leave the sandbox before it has tried.
pub const INSIDE_FIRST: &str = "Builds, tests and package installs work inside your sandbox: the caches of Go, Cargo, npm, Yarn, pip and uv are writable there. Run every command inside the sandbox first, and ask to run it outside only when you saw it blocked there.";

/// Below the home directory.
const IN_HOME: [&str; 12] = [
    "go/pkg/mod",
    "go/pkg/sumdb",
    ".cargo/registry",
    ".cargo/git",
    // Cargo's locks around the two, and its record of what in them was used.
    ".cargo/.package-cache",
    ".cargo/.package-cache-mutate",
    ".cargo/.global-cache",
    ".cargo/.global-cache-journal",
    ".npm/_cacache",
    ".npm/_logs",
    ".yarn/berry",
    // uv keeps it there on macOS too.
    ".cache/uv",
];

/// Below the directory the system gives caches.
const IN_CACHES: [&str; 6] = [
    "go-build",
    "golangci-lint",
    "goimports",
    "staticcheck",
    "pip",
    "Yarn",
];

/// The directories and files agents and verify commands may write. A place that is a link is left
/// out: writing through it would reach wherever it leads.
#[must_use]
pub fn writable(home: &Path) -> Vec<String> {
    if !home.is_absolute() {
        return Vec::new();
    }
    let caches = home.join(if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    });
    IN_HOME
        .iter()
        .map(|d| home.join(d))
        .chain(IN_CACHES.iter().map(|d| caches.join(d)))
        .filter(|p| !p.is_symlink())
        .map(|p| p.display().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_but_no_programs_or_settings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let all = writable(home);
        let has = |p: &str| all.contains(&home.join(p).display().to_string());
        assert!(has("go/pkg/mod") && has(".cargo/registry") && has(".npm/_cacache"));
        assert!(all.iter().any(|p| p.ends_with("/go-build")));
        for closed in [
            ".cargo/bin/cargo",
            ".cargo/config.toml",
            "go/bin/x",
            ".npmrc",
            ".npm/_npx",
        ] {
            let closed = home.join(closed);
            assert!(!all.iter().any(|p| closed.starts_with(p)), "{closed:?}");
        }
        assert!(writable(Path::new("")).is_empty());
    }

    #[test]
    fn a_linked_cache_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("go/pkg")).unwrap();
        std::os::unix::fs::symlink("/etc", dir.path().join("go/pkg/mod")).unwrap();
        assert!(!writable(dir.path()).iter().any(|p| p.ends_with("/mod")));
    }
}
