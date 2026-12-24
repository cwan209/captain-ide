use super::*;

/// What a click on the first character of `needle` in `text` opens, as text.
fn click(text: &str, needle: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let i = text[..text.find(needle).unwrap()].chars().count();
    let (range, target) = at(&chars, i)?;
    assert!(range.contains(&i));
    Some(match target {
        Target::Url(u) => u,
        Target::File(refs) => refs
            .iter()
            .map(|r| match r.line {
                Some(n) => format!("{} @{n}", r.path),
                None => r.path.clone(),
            })
            .collect::<Vec<_>>()
            .join(" | "),
    })
}

#[test]
fn addresses_end_where_the_sentence_goes_on() {
    let c = |t, n| click(t, n).unwrap_or_default();
    assert_eq!(c("(see https://a.b/c).", "a.b"), "https://a.b/c");
    assert_eq!(
        c("看 https://a.b/c?x=1，然后", "https"),
        "https://a.b/c?x=1"
    );
    assert_eq!(c("https://a.b/x_(y) z", "x_"), "https://a.b/x_(y)");
    assert_eq!(c("**https://a.b/pull/12**", "pull"), "https://a.b/pull/12");
    assert_eq!(c("mail mailto:a@b.c now", "a@b"), "mailto:a@b.c");
    assert_eq!(click("say https:// only", "https"), None);
    assert_eq!(click("vscode://file/a/b.rs", "file"), None);
}

#[test]
fn paths_as_agents_write_them() {
    let c = |t, n| click(t, n).unwrap_or_default();
    assert_eq!(c("at src/foo.rs:81.", "foo"), "src/foo.rs @81");
    assert_eq!(c("Update(src/foo.rs:81:5)", "src"), "src/foo.rs @81");
    assert_eq!(c("`src/foo.rs:81-90`", "src"), "src/foo.rs @81");
    assert_eq!(c("a/b.ts#L7-L9", "b.ts"), "a/b.ts @7");
    assert_eq!(c("@docs/PLAN.md", "docs"), "docs/PLAN.md");
    assert_eq!(c("wrote ~/x/REPORT.md, done", "REPORT"), "~/x/REPORT.md");
    assert_eq!(c("see REPORT.md", "REPORT"), "REPORT.md");
    assert_eq!(c("│ pane.rs:12 │", "pane"), "pane.rs @12");
    assert_eq!(c("看/tmp/a.md就行", "tmp"), "/tmp/a.md");
    assert_eq!(c("docs/设计.md", "docs"), "docs/设计.md");
    assert_eq!(c("看docs/a.md", "docs"), "看docs/a.md | docs/a.md");
}

#[test]
fn words_that_only_look_like_paths_stay_words() {
    for (text, on) in [
        ("and/or", "and"),
        ("run /help now", "help"),
        ("self.id", "self"),
        ("Node.js", "Node"),
        ("v1.2/v1.3", "v1"),
        ("src/**/*.rs", "rs"),
        ("…/foo.rs", "foo"),
        ("2026/12/22", "12"),
    ] {
        assert_eq!(click(text, on), None, "{text}");
    }
}

#[test]
fn link_destinations_open_the_web_or_a_file_and_no_other_scheme() {
    let file = |p: &str, line| {
        Some(Target::File(vec![PathRef {
            path: p.into(),
            line,
        }]))
    };
    assert!(openable("HTTP://a") && !openable("https://a\n"));
    assert_eq!(
        from_uri("https://a.b"),
        Some(Target::Url("https://a.b".into()))
    );
    assert_eq!(from_uri("file:///a/b%20c.md"), file("/a/b c.md", None));
    assert_eq!(from_uri("file://mac.local/a.rs#L3"), file("/a.rs", Some(3)));
    assert_eq!(from_uri("docs/a.md:4"), file("docs/a.md", Some(4)));
    for no in ["vscode://x", "x-man-page://ls", "#top", "", "a%0Ab"] {
        assert_eq!(from_uri(no), None, "{no}");
    }
    // A name may hold a `%` of its own.
    assert_eq!(from_uri("涨 5%.md"), file("涨 5%.md", None));
    // Not an address either: it is looked for as a file, and there is none.
    assert_eq!(
        from_uri("javascript:alert(1)"),
        file("javascript:alert(1)", None)
    );
}

#[test]
fn only_an_existing_regular_file_resolves_and_the_nearest_project_wins() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let repo = ws.join("app");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("src/Evil.app")).unwrap();
    std::fs::write(repo.join("src/a.rs"), "x").unwrap();
    std::fs::write(tmp.path().join("out.md"), "x").unwrap();
    let r = |p: &str| {
        let p = path(p).unwrap_or(PathRef {
            path: p.into(),
            line: None,
        });
        resolve(&[p], std::slice::from_ref(&ws), Some(tmp.path()))
    };
    let found = Found {
        root: Some(repo.clone()),
        file: repo.join("src/a.rs"),
        line: Some(8),
    };
    // In a repository of the workspace, by any of its names.
    assert_eq!(r("src/a.rs:8"), Some(found.clone()));
    assert_eq!(r("app/src/a.rs:8"), Some(found));
    // Outside every project: no folder to open with it.
    assert_eq!(r("~/out.md").unwrap().root, None);
    assert_eq!(r("src/gone.rs"), None);
    assert_eq!(r("src/Evil.app"), None, "a folder never opens");
    let shown = |p: &str| folder(&[path(p).unwrap()], std::slice::from_ref(&ws), None);
    assert_eq!(shown("app/src/Evil.app"), Some(repo.join("src/Evil.app")));
    assert_eq!(shown("app/src/a.rs"), None);
}

/// A pasted blob froze the window, and again each time it was opened (C23).
#[test]
fn a_long_run_without_spaces_is_read_once() {
    let find = |text: &str| {
        let chars: Vec<char> = text.chars().collect();
        next_path(&chars, 0).map(|(r, p)| (chars[r].iter().collect::<String>(), p.path))
    };
    let began = std::time::Instant::now();
    for unit in ["字", "aGk/", "a.rs字"] {
        let blob = unit.repeat(100_000 / unit.chars().count());
        assert_eq!(find(&blob), None, "{unit}: data, not a path");
        let after = find(&format!("{blob} src/a.rs."));
        assert_eq!(after, Some(("src/a.rs".into(), "src/a.rs".into())));
    }
    assert!(began.elapsed().as_secs() < 10, "{:?}", began.elapsed());
    let long = format!("{}a.rs", "folder/".repeat(300));
    assert_eq!(find(&long), Some((long.clone(), long)));
    assert_eq!(
        find("看/tmp/a.md就行"),
        Some(("/tmp/a.md".into(), "/tmp/a.md".into()))
    );
}
