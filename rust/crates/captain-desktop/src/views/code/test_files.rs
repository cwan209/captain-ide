//! Hiding the tests among the changed files (Luke 12/24): which files are tests, and whether they
//! are hidden, kept in `<captain home>/desktop-code-list.json` for every task and the next start.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::saved;

/// Folders that hold tests in most languages. Not `spec`: that is as often a specification.
const DIRS: [&str; 6] = [
    "test",
    "tests",
    "__tests__",
    "__snapshots__",
    "testdata",
    "e2e",
];
/// `x.test.ts`, `x.spec.ts`: elsewhere `.spec.` is a specification (`api.spec.yaml`).
const DOTTED: [&str; 10] = [
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "snap",
];
/// Languages that name a file after its class: `LoginTest.java`.
const CLASSES: [&str; 9] = [
    "java", "kt", "kts", "groovy", "scala", "cs", "swift", "php", "m",
];

/// Whether a file is a test or only there for tests, by the usual names. What it holds is not
/// read, so Rust tests inside a source file do not count.
#[must_use]
pub fn is_test(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or(path);
    let dir = |d: &&str| DIRS.contains(&d.to_ascii_lowercase().as_str());
    // Go's helpers for the tests of others: `cache/cachetest`, as in the standard library.
    let helper = |two: &[&str]| two[1].strip_suffix("test") == Some(two[0]);
    if parts.iter().any(dir) || parts.windows(2).any(helper) {
        return true;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let word = |w: &str| stem == w || stem.ends_with(&format!("_{w}"));
    stem == "conftest"
        || word("test")
        || word("tests")
        || (ext == "rb" && word("spec"))
        || (ext == "py" && stem.starts_with("test_"))
        || (DOTTED.contains(&ext) && stem.split('.').skip(1).any(|p| p == "test" || p == "spec"))
        || name.ends_with(".tftest.hcl")
        || (CLASSES.contains(&ext)
            && ["Test", "Tests", "TestCase", "Spec"]
                .iter()
                .any(|end| stem.ends_with(end)))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    hide_tests: bool,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-code-list.json")
}

/// The choice, one for all tasks. `file`: none in tests, which write nothing.
#[derive(Debug, Default)]
pub struct HideTests {
    on: bool,
    file: Option<PathBuf>,
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for HideTests {}

impl HideTests {
    /// Reads the last choice.
    #[must_use]
    pub fn kept_in(file: PathBuf) -> Self {
        Self {
            on: saved::read::<Saved>(&file).is_some_and(|s| s.hide_tests),
            file: Some(file),
        }
    }

    #[must_use]
    pub const fn on(&self) -> bool {
        self.on
    }

    pub fn set(&mut self, on: bool) {
        self.on = on;
        if let Some(file) = &self.file {
            saved::write(file, &Saved { hide_tests: on });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_tests_by_the_usual_names() {
        for path in [
            "lib/cache_test.go",
            "lib/cache/cachetest/fake.go",
            "ui/App.test.tsx",
            "ui/app.spec.ts",
            "ui/__tests__/app.ts",
            "ui/app.test.ts.snap",
            "app/test_login.py",
            "app/conftest.py",
            "crates/x/tests/ui.rs",
            "src/views/tests.rs",
            "src/views/tree_tests.rs",
            "src/test/java/a/Helper.java",
            "a/LoginTest.java",
            "a/LoginTests.swift",
            "models/user_spec.rb",
            "main.tftest.hcl",
            "web/Tests/run.sh",
        ] {
            assert!(is_test(path), "{path}");
        }
        for path in [
            "src/latest.rs",
            "a/Latest.java",
            "a/Contest.java",
            "contest/entry.go",
            "docs/spec/api.md",
            "api.spec.yaml",
            "src/testing.rs",
            "src/attest/sign.go",
            "test_plan.md",
            "README.md",
        ] {
            assert!(!is_test(path), "{path}");
        }
    }

    #[test]
    fn the_choice_is_there_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut hide = HideTests::kept_in(path(dir.path()));
        assert!(!hide.on());
        hide.set(true);
        assert!(HideTests::kept_in(path(dir.path())).on());
    }
}
