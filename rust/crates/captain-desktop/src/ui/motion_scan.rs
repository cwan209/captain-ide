//! The check behind `ui::motion`'s rule: nothing in the app uses the animations that redraw the
//! window for as long as they are on screen. It reads the source, so it also sees what no test
//! opens.

use std::path::{Path, PathBuf};

/// What redraws without end, `ui::motion` having the replacement.
const ENDLESS: [&str; 7] = [
    "Spinner::new(",
    "ShimmerText::new(",
    "Skeleton::new(",
    ".repeat()", // of an `Animation`; a string's takes a count
    ".repeat_synced()",
    ".loading(", // a button's own spinner
    "request_animation_frame(",
];

fn app_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            app_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("motion_scan.rs") {
            out.push(p);
        }
    }
}

fn slips(rel: &str, src: &str) -> Vec<String> {
    src.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .filter(|(_, l)| ENDLESS.iter().any(|c| l.contains(c)))
        .map(|(i, l)| format!("{rel}:{}: {}", i + 1, l.trim()))
        .collect()
}

#[test]
fn nothing_redraws_the_window_without_end() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    app_files(&root, &mut files);
    assert!(files.len() > 50, "found only {} files", files.len());
    let found: Vec<String> = files
        .iter()
        .flat_map(|f| {
            let rel = f.strip_prefix(&root).unwrap().to_string_lossy();
            slips(&rel, &std::fs::read_to_string(f).unwrap())
        })
        .collect();
    assert!(
        found.is_empty(),
        "these redraw the whole window every frame; ui::motion says what to use:\n{}",
        found.join("\n")
    );
}

#[test]
fn it_sees_the_old_spinner() {
    let old = "        Spinner::new().xsmall().color(tone).into_any_element()";
    assert_eq!(slips("views/status_mark.rs", old).len(), 1);
    assert!(slips("a.rs", "let bar = \"─\".repeat(8);").is_empty());
    assert!(slips("a.rs", "// not Spinner::new()").is_empty());
}
