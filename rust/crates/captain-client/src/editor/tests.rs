use std::collections::HashSet;

use super::*;

fn lookup(chosen: Option<&str>, macos: bool) -> Lookup {
    Lookup {
        chosen: chosen.map(str::to_owned),
        path_var: Some("/u/bin:relative".to_owned()),
        home: Some(PathBuf::from("/Users/l")),
        macos,
    }
}

fn files(list: &[&str]) -> impl Fn(&Path) -> bool {
    let set: HashSet<PathBuf> = list.iter().map(PathBuf::from).collect();
    move |p: &Path| set.contains(p)
}

fn target(file: Option<&str>, line: Option<u32>) -> Target {
    Target {
        dir: PathBuf::from("/w/t_1"),
        file: file.map(str::to_owned),
        line,
    }
}

#[test]
fn auto_detect_finds_an_app_bundle_without_path_and_prefers_cursor() {
    let exists = files(&[
        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
        "/Users/l/Applications/Cursor.app/Contents/Resources/app/bin/cursor",
    ]);
    let e = resolve(&lookup(None, true), &exists).unwrap();
    assert_eq!(e.label, "Cursor");
    assert!(e.detected);
    assert_eq!(e.goto, Goto::Flag);
}

#[test]
fn path_beats_bundle_and_relative_path_entries_are_ignored() {
    let exists = files(&[
        "/u/bin/zed",
        "/Applications/Zed.app/Contents/MacOS/cli",
        "relative/code",
    ]);
    let e = resolve(&lookup(None, true), &exists).unwrap();
    assert_eq!(e.program, PathBuf::from("/u/bin/zed"));
}

#[test]
fn nothing_found_falls_back_to_open_on_macos_only() {
    let none = files(&[]);
    let e = resolve(&lookup(None, true), &none).unwrap();
    assert_eq!(e.goto, Goto::Open);
    assert!(resolve(&lookup(None, false), &none).is_none());
}

#[test]
fn a_chosen_known_name_is_found_like_auto_detect() {
    let exists = files(&[
        "/Applications/Cursor.app/Contents/Resources/app/bin/cursor",
        "/Applications/IntelliJ IDEA CE.app/Contents/MacOS/idea",
    ]);
    let e = resolve(&lookup(Some("idea"), true), &exists).unwrap();
    assert_eq!(e.label, "IntelliJ IDEA");
    assert_eq!(e.goto, Goto::LineFlag);
    assert!(!e.detected);
}

#[test]
fn a_chosen_path_or_unknown_command_runs_as_written() {
    let none = files(&[]);
    let e = resolve(&lookup(Some("/opt/x/bin/code"), true), &none).unwrap();
    assert_eq!(e.program, PathBuf::from("/opt/x/bin/code"));
    assert_eq!(e.goto, Goto::Flag, "style comes from the file name");
    let e = resolve(&lookup(Some("nova"), true), &none).unwrap();
    assert_eq!(e.program, PathBuf::from("nova"));
    assert_eq!(e.goto, Goto::None);
    assert_eq!(e.label, "nova");
    let e = resolve(&lookup(Some("open"), true), &none).unwrap();
    assert_eq!(e.goto, Goto::Open);
}

#[test]
fn args_open_the_folder_then_the_file_at_its_line() {
    let ed = |goto| Editor {
        program: PathBuf::from("x"),
        label: "x".into(),
        goto,
        detected: false,
    };
    let dir_only = target(None, None);
    assert_eq!(ed(Goto::Flag).args(&dir_only), ["/w/t_1"]);
    assert_eq!(ed(Goto::Open).args(&dir_only), ["/w/t_1"]);
    let at = target(Some("src/a.rs"), Some(12));
    assert_eq!(
        ed(Goto::Flag).args(&at),
        ["/w/t_1", "-g", "/w/t_1/src/a.rs:12"]
    );
    assert_eq!(ed(Goto::Colon).args(&at), ["/w/t_1", "/w/t_1/src/a.rs:12"]);
    assert_eq!(
        ed(Goto::LineFlag).args(&at),
        ["/w/t_1", "--line", "12", "/w/t_1/src/a.rs"]
    );
    let file = Path::new("/x/a.rs");
    assert_eq!(ed(Goto::Flag).file_args(file, Some(3)), ["-g", "/x/a.rs:3"]);
    assert_eq!(ed(Goto::Open).file_args(file, Some(3)), ["-t", "/x/a.rs"]);
    assert_eq!(ed(Goto::None).args(&at), ["/w/t_1", "/w/t_1/src/a.rs"]);
    assert_eq!(ed(Goto::Open).args(&at), ["-t", "/w/t_1/src/a.rs"]);
    let no_line = target(Some("a b.rs"), None);
    assert_eq!(
        ed(Goto::Flag).args(&no_line),
        ["/w/t_1", "-g", "/w/t_1/a b.rs"]
    );
    assert_eq!(
        ed(Goto::LineFlag).args(&no_line),
        ["/w/t_1", "/w/t_1/a b.rs"]
    );
}

#[test]
fn config_editor_reads_a_string_only() {
    let dir = std::env::temp_dir().join(format!("capi-editor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("config.json");
    std::fs::write(&p, r#"{"editor": " zed "}"#).unwrap();
    assert_eq!(config_editor(&p).as_deref(), Some("zed"));
    std::fs::write(&p, r#"{"editor": 3}"#).unwrap();
    assert_eq!(config_editor(&p), None);
    std::fs::write(&p, "not json").unwrap();
    assert_eq!(config_editor(&p), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn captain_editor_beats_config() {
    let env = crate::Env::from_pairs([("CAPTAIN_EDITOR", "subl"), ("HOME", "/nonexistent")]);
    assert_eq!(Lookup::from_env(&env).chosen.as_deref(), Some("subl"));
}

#[test]
fn launch_runs_the_program_with_its_args() {
    let e = Editor {
        program: PathBuf::from("/definitely/not/here"),
        label: "x".into(),
        goto: Goto::None,
        detected: false,
    };
    assert!(e.launch(&target(None, None)).is_err());
}

#[test]
fn an_editor_that_needs_a_terminal_is_not_said_to_be_open() {
    let ed = resolve(&lookup(Some("nano"), true), &files(&["/u/bin/nano"])).unwrap();
    let why = ed.launch(&target(None, None)).unwrap_err().to_string();
    assert!(why.contains("inside a terminal"), "{why}");
}
