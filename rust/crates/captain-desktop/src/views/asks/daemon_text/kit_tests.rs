//! What the tests of every shape check.

use super::{Next, said};
use crate::store::model::Ask;
use crate::ui::language::set_for_this_thread;

pub fn ask(kind: &str, run: Option<&str>, body: &str) -> Ask {
    Ask {
        id: "a_1".into(),
        kind: kind.into(),
        run_id: run.map(Into::into),
        body: body.into(),
        ..Ask::default()
    }
}

fn has_han(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Each body as the daemon writes it, with what the card must keep and offer, reads in the app's
/// language without ids or commands.
pub fn reads_well(bodies: Vec<(Ask, &str, Next)>) {
    for (a, keeps, next) in bodies {
        for english in [false, true] {
            set_for_this_thread(Some(english));
            let s = said(&a).unwrap_or_else(|| panic!("no words for {}", a.body));
            set_for_this_thread(None);
            assert_eq!(s.next, next, "{}", a.body);
            assert!(s.text.contains(keeps), "{keeps} missing in {}", s.text);
            for bad in ["capi", "r_01a", " t_1", "daemon", "Run ", "..", "。。"] {
                assert!(!s.text.contains(bad), "{bad} in {}", s.text);
            }
            // A leader's own question stays in its own words.
            if !a.body.starts_with("The leader of") {
                assert_eq!(has_han(&s.text), !english, "{}", s.text);
            }
            assert_eq!(has_han(s.label), !english);
        }
    }
}

/// The markers are the daemon's words: one reworded there would bring its raw English back here.
/// A file split into child modules still counts as that file.
pub fn daemon_writes(files: &[(&str, &[&str])]) {
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../captain-daemon/src/domains");
    for (file, markers) in files {
        let path = src.join(file);
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        for child in std::fs::read_dir(path.with_extension(""))
            .into_iter()
            .flatten()
            .flatten()
        {
            if !child.file_name().to_string_lossy().ends_with("tests.rs") {
                text += &std::fs::read_to_string(child.path()).unwrap_or_default();
            }
        }
        let text = text.replace("Captain", "Capi");
        for m in *markers {
            assert!(text.contains(m), "{file} no longer writes {m:?}");
        }
    }
}
