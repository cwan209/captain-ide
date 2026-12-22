//! Screenshot baselines shared by the driver harnesses (`tests/screens.rs`, `tests/pages_screens.rs`).
//!
//! Baselines live in tests/screens/<os>/. A missing or different screenshot is a failure and the
//! actual image stays in the harness's scratch dir (and in `$CAPTAIN_DESKTOP_SCREENS_OUT` when set);
//! `CAPTAIN_DESKTOP_BLESS=1` writes the actual images as the new baselines instead.

use std::path::{Path, PathBuf};

use image::RgbaImage;

/// A pixel counts as different past this channel distance (anti-aliasing noise stays under).
const CHANNEL_TOLERANCE: u8 = 16;
/// Pixels allowed to differ. One Mac renders both sides (scripts/mac/check.ts), so this is slack for
/// noise only: at 0.2 % of the picture a whole new button and a renamed tab passed (12/22).
const MAX_DIFF_PIXELS: usize = 60;

/// An empty scratch directory for one harness's screenshots.
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn baseline_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/screens")
        .join(std::env::consts::OS)
}

/// Compares (or with `CAPTAIN_DESKTOP_BLESS` writes) each named screenshot against its baseline.
pub fn compare_all(names: &[String], out: &Path) -> Vec<String> {
    let bless = std::env::var_os("CAPTAIN_DESKTOP_BLESS").is_some();
    let export = std::env::var_os("CAPTAIN_DESKTOP_SCREENS_OUT").map(PathBuf::from);
    let base = baseline_dir();
    let mut failures = Vec::new();
    for name in names {
        let file = format!("{name}.png");
        let actual = out.join(&file);
        if let Some(dir) = &export {
            std::fs::create_dir_all(dir).expect("export dir");
            std::fs::copy(&actual, dir.join(&file)).expect("export screenshot");
        }
        if bless {
            std::fs::create_dir_all(&base).expect("baseline dir");
            std::fs::copy(&actual, base.join(&file)).expect("bless");
            continue;
        }
        let Ok(expected) = image::open(base.join(&file)) else {
            failures.push(format!("{file}: no baseline in {}", base.display()));
            continue;
        };
        let actual = image::open(&actual).expect("actual screenshot").to_rgba8();
        if let Some(why) = differ(&expected.to_rgba8(), &actual) {
            failures.push(format!("{file}: {why}"));
        }
    }
    failures
}

fn differ(expected: &RgbaImage, actual: &RgbaImage) -> Option<String> {
    if expected.dimensions() != actual.dimensions() {
        return Some(format!(
            "size {:?}, baseline {:?}",
            actual.dimensions(),
            expected.dimensions()
        ));
    }
    let differing = expected
        .pixels()
        .zip(actual.pixels())
        .filter(|(e, a)| {
            e.0.iter()
                .zip(a.0)
                .any(|(x, y)| x.abs_diff(y) > CHANNEL_TOLERANCE)
        })
        .count();
    (differing > MAX_DIFF_PIXELS).then(|| format!("{differing} pixels differ"))
}
