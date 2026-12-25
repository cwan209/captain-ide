use super::*;
use semver::Version;

mod install;

fn rel(tag: &str, draft: bool, pre: bool) -> Release {
    Release {
        tag_name: tag.into(),
        draft,
        prerelease: pre,
    }
}

fn v(s: &str) -> Version {
    parse_version(s).unwrap()
}

#[test]
fn semver_order_with_prereleases() {
    let order = [
        "v0.1.0",
        "v0.2.0-pre.3",
        "v0.2.0-pre.10",
        "v0.2.0",
        "0.2.1",
        "v0.3.0-pre.1",
        "v0.3.0",
        "v1.0.0",
    ];
    for w in order.windows(2) {
        assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
    }
    assert_eq!(v("v0.2.0"), v("0.2.0"));
    assert_eq!(parse_version("v2-pre"), None);
    assert_eq!(parse_version("latest"), None);
}

#[test]
fn without_an_installed_version_stable_first_else_newest_prerelease() {
    assert_eq!(
        pick_release(
            &[
                rel("v0.3.0", true, false),
                rel("v0.3.0-pre.1", false, true),
                rel("v0.2.0", false, false),
                rel("v0.1.0", false, false),
            ],
            None
        ),
        Some("v0.2.0")
    );
    assert_eq!(
        pick_release(
            &[
                rel("v0.1.0-pre.2", false, true),
                rel("v0.1.0-pre.1", false, true)
            ],
            None
        ),
        Some("v0.1.0-pre.2")
    );
    // A release GitHub calls stable whose tag says prerelease is a prerelease.
    assert_eq!(
        pick_release(
            &[
                rel("v0.3.0-rc.1", false, false),
                rel("v0.2.0", false, false)
            ],
            None
        ),
        Some("v0.2.0")
    );
    assert_eq!(pick_release(&[rel("v1.0.0", true, true)], None), None);
    assert_eq!(pick_release(&[rel("nightly", false, false)], None), None);
}

#[test]
fn a_prerelease_user_is_not_moved_back_to_the_last_stable() {
    let list = [
        rel("v0.3.0-pre.2", false, true),
        rel("v0.3.0-pre.1", false, true),
        rel("v0.2.0", false, false),
    ];
    assert_eq!(
        pick_release(&list, Some(&v("v0.3.0-pre.1"))),
        Some("v0.3.0-pre.2")
    );
    assert_eq!(pick_release(&list, Some(&v("v0.3.0-pre.2"))), None);
    // The stable that follows the prerelease line is picked over an older prerelease.
    let list = [
        rel("v0.3.0", false, false),
        rel("v0.3.0-pre.2", false, true),
        rel("v0.2.0", false, false),
    ];
    assert_eq!(
        pick_release(&list, Some(&v("v0.3.0-pre.1"))),
        Some("v0.3.0")
    );
}

/// By default `capi upgrade` follows main: the newest release of any kind, stable users included.
#[test]
fn the_default_follows_main_prereleases() {
    let list = [
        rel("v0.2.1-main.202612210600", false, true),
        rel("v0.2.1-main.202612201800", false, true),
        rel("v0.3.0", true, false),
        rel("v0.2.0", false, false),
        rel("nightly", false, true),
    ];
    assert_eq!(pick_newest(&list, None), Some("v0.2.1-main.202612210600"));
    assert_eq!(
        pick_newest(&list, Some(&v("v0.2.0"))),
        Some("v0.2.1-main.202612210600")
    );
    assert_eq!(
        pick_newest(&list, Some(&v("v0.2.1-main.202612201800"))),
        Some("v0.2.1-main.202612210600")
    );
    assert_eq!(
        pick_newest(&list, Some(&v("v0.2.1-main.202612210600"))),
        None
    );
    // --stable keeps the old rule: a stable install stays on stable.
    assert_eq!(pick_release(&list, Some(&v("v0.2.0"))), None);
    // A stable release that follows main's prereleases wins over them.
    let list = [
        rel("v0.2.1", false, false),
        rel("v0.2.1-main.202612210600", false, true),
    ];
    assert_eq!(
        pick_newest(&list, Some(&v("v0.2.1-main.202612210600"))),
        Some("v0.2.1")
    );
}

#[test]
fn a_stable_user_stays_on_stable_and_never_goes_back() {
    let list = [
        rel("v0.4.0-pre.1", false, true),
        rel("v0.3.0", false, false),
        rel("v0.2.0", false, false),
    ];
    assert_eq!(pick_release(&list, Some(&v("v0.2.0"))), Some("v0.3.0"));
    assert_eq!(pick_release(&list, Some(&v("v0.3.0"))), None);
    assert_eq!(pick_release(&list, Some(&v("v0.5.0"))), None);
    // List order does not matter: the newest by version wins.
    let list = [rel("v0.2.0", false, false), rel("v0.3.0", false, false)];
    assert_eq!(pick_release(&list, Some(&v("v0.1.0"))), Some("v0.3.0"));
}

#[test]
fn the_gate_refuses_older_or_uncomparable_builds() {
    let refused = |i, n| version_gate(i, n, false).unwrap_err();
    let e = refused(Some("v0.3.0"), Some("v0.2.0"));
    assert_eq!(e.code(), ErrorCode::Conflict);
    let msg = e.to_string();
    assert!(msg.contains("v0.2.0") && msg.contains("v0.3.0"), "{msg}");
    assert!(format!("{e:?}").contains("--allow-downgrade"), "{e:?}");
    refused(Some("v0.2.0"), Some("v0.2.0-pre.3"));
    refused(Some("v0.2.0"), None);
    refused(Some("v0.2.0"), Some("garbage"));
    refused(Some("garbage"), Some("v0.2.0"));
    for (i, n) in [
        (Some("v0.3.0"), Some("v0.2.0")),
        (Some("v0.2.0"), None),
        (Some("garbage"), Some("v0.2.0")),
    ] {
        assert_eq!(version_gate(i, n, true).unwrap(), Gate::Proceed);
    }
    assert_eq!(
        version_gate(Some("v0.2.0"), Some("v0.2.0"), false).unwrap(),
        Gate::Same
    );
    assert_eq!(
        version_gate(Some("v0.2.0-pre.3"), Some("v0.2.0"), false).unwrap(),
        Gate::Proceed
    );
    // An install from before VERSION compares with nothing.
    assert_eq!(version_gate(None, None, false).unwrap(), Gate::Proceed);
    assert_eq!(
        version_gate(None, Some("v0.1.0"), false).unwrap(),
        Gate::Proceed
    );
}

#[test]
fn tags_that_cannot_go_into_a_url_are_refused() {
    for ok in ["v0.2.0", "v0.2.0-pre.3", "0.1_a"] {
        assert!(check_tag(ok).is_ok(), "{ok}");
    }
    for bad in [
        "", "..", ".", "-x", "v1/../x", "v1?x=1", "v1 2", "v1%2f", "v1\n",
    ] {
        assert_eq!(
            check_tag(bad).unwrap_err().code(),
            ErrorCode::Validation,
            "{bad}"
        );
    }
}

#[test]
fn options() {
    let o = parse(&["--from".into(), "/t.tgz".into(), "--force".into()]).unwrap();
    assert_eq!(o.from, Some(PathBuf::from("/t.tgz")));
    assert!(o.force);
    assert!(!o.allow_downgrade);
    assert!(
        parse(&["--allow-downgrade".into()])
            .unwrap()
            .allow_downgrade
    );
    assert!(SELF_UPDATE_USAGE.contains("--allow-downgrade"));
    assert!(parse(&["--stable".into()]).unwrap().stable);
    assert!(SELF_UPDATE_USAGE.contains("--stable"));
    assert_eq!(
        parse(&["--version".into()]).unwrap_err().code(),
        ErrorCode::Usage
    );
    assert_eq!(
        parse(&["--nope".into()]).unwrap_err().code(),
        ErrorCode::Usage
    );
}

#[test]
fn prune_keeps_current_and_previous() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().display().to_string();
    let env = Env::from_pairs([("HOME", "/u"), ("CAPTAIN_HOME", home.as_str())]);
    let l = install_layout(&env);
    for h in ["a", "b", "c"] {
        std::fs::create_dir_all(l.daemon_dir.join(h)).unwrap();
        std::fs::write(l.daemon_dir.join(h).join("BUILD_HASH"), h).unwrap();
    }
    std::fs::create_dir_all(l.daemon_dir.join("notabuild")).unwrap();
    std::os::unix::fs::symlink("c", &l.current).unwrap();
    assert_eq!(prune(&l, &l.daemon_dir.join("b")), vec!["a".to_owned()]);
    assert!(l.daemon_dir.join("notabuild").exists());
}
