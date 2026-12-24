//! The check that keeps tests from opening things on the machine they run on: app code starts
//! programs only from the files listed here, and what the person would see opens only through
//! `ui::launch`. It reads the source, so CI's Linux job catches a slip that shows only on a Mac.

use std::path::{Path, PathBuf};

/// Files that may start a program, with what they start. Anything that comes up in front of the
/// person (browser, Finder, editor) belongs in `ui/launch.rs`, or in GPUI's `cx.open_url`.
const MAY_START: [&str; 7] = [
    "problems/airdrop.rs",     // the AirDrop window; only `ui/launch.rs` calls it
    "problems/facts.rs",       // date
    "problems/send.rs",        // curl
    "store/shell_env.rs",      // the login shell
    "store/start.rs",          // capi
    "ui/launch.rs",            // the real launcher
    "views/captain/attach.rs", // sips
];

/// Calls that open something for real: only the launcher makes them.
const OPENS: [&str; 3] = [".launch(", ".launch_file(", "airdrop::open("];

fn app_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            app_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs")
            && !name.contains("tests")
            && name != "launch_scan.rs"
        {
            out.push(p);
        }
    }
}

fn slips(rel: &str, src: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (i, line) in src.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        let starts = line.contains("Command::new(") && !MAY_START.contains(&rel);
        let opens = rel != "ui/launch.rs" && OPENS.iter().any(|c| line.contains(c));
        if starts || opens {
            found.push(format!("{rel}:{}: {}", i + 1, line.trim()));
        }
    }
    found
}

#[test]
fn only_the_launcher_opens_programs() {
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
        "start these through ui::launch (or cx.open_url), so tests can replace them:\n{}",
        found.join("\n")
    );
}

#[test]
fn it_sees_the_old_sign_in_opener() {
    let old =
        "fn open_url(url: &str) {\n    let _ = std::process::Command::new(\"open\").arg(url);\n}";
    assert_eq!(slips("views/connectors/view.rs", old).len(), 1);
    assert_eq!(
        slips("views/task/editor.rs", "match ed.launch(&t) {").len(),
        1
    );
    assert!(slips("ui/launch.rs", old).is_empty());
    assert!(slips("views/x.rs", "// Command::new(\"open\")").is_empty());
}
