use super::*;
use crate::upkeep::layout::install_layout;

fn plist(id: &str, hash: &str) -> String {
    format!(
        "<plist><dict>\n\t<key>CFBundleIdentifier</key>\n\t<string>{id}</string>\n\
         \t<key>CaptainBuildHash</key>\n\t<string>{hash}</string>\n</dict></plist>\n"
    )
}

fn write_app(app: &Path, text: &str) {
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), text).unwrap();
}

fn env(home: &Path) -> Env {
    let h = home.display().to_string();
    let c = home.join(".captain").display().to_string();
    Env::from_pairs([("HOME", h.as_str()), ("CAPTAIN_HOME", c.as_str())])
}

#[test]
fn reads_a_key_only_from_its_own_string() {
    let p = plist(BUNDLE_ID, "abc123");
    assert_eq!(
        plist_string(&p, "CFBundleIdentifier").as_deref(),
        Some(BUNDLE_ID)
    );
    assert_eq!(
        plist_string(&p, "CaptainBuildHash").as_deref(),
        Some("abc123")
    );
    assert_eq!(plist_string(&p, "Missing"), None);
    // A key whose value is not a string must not borrow the next key's string.
    let t = "<key>NSHighResolutionCapable</key>\n<true/>\n<key>X</key>\n<string>y</string>";
    assert_eq!(plist_string(t, "NSHighResolutionCapable"), None);
}

#[test]
fn the_app_goes_in_home_applications_unless_overridden() {
    let e = Env::from_pairs([("HOME", "/Users/x")]);
    assert_eq!(
        app_path(&e),
        PathBuf::from("/Users/x/Applications/Quoll.app")
    );
    let e = Env::from_pairs([("HOME", "/Users/x"), ("CAPTAIN_APPS_DIR", "/tmp/apps")]);
    assert_eq!(app_path(&e), PathBuf::from("/tmp/apps/Quoll.app"));
}

#[test]
fn ours_needs_the_bundle_id_and_one_of_this_homes_builds() {
    let d = tempfile::tempdir().unwrap();
    let e = env(d.path());
    let l = install_layout(&e);
    std::fs::create_dir_all(l.daemon_dir.join("abc123")).unwrap();
    let app = app_path(&e);
    write_app(&app, &plist(BUNDLE_ID, "abc123"));
    assert!(is_our_app(&app, &l));
    write_app(&app, &plist(TEST_BUNDLE_ID, "abc123"));
    assert!(is_our_app(&app, &l), "a test build is removed too");
    write_app(&app, &plist(BUNDLE_ID, "other9"));
    assert!(!is_our_app(&app, &l), "another Quoll home's build");
    write_app(&app, &plist("com.example.captain", "abc123"));
    assert!(!is_our_app(&app, &l), "someone else's app");
    write_app(&app, &plist(BUNDLE_ID, "../abc123"));
    assert!(!is_our_app(&app, &l));
}

#[test]
fn doctor_row_matches_the_daemon_build() {
    let d = tempfile::tempdir().unwrap();
    let app = d.path().join("Quoll.app");
    assert_eq!(
        app_check(&app, None),
        None,
        "a checkout has nothing to compare"
    );
    let missing = app_check(&app, Some("abc123")).unwrap();
    assert_eq!(missing.status, CheckStatus::Warn);
    assert!(missing.fix.is_some());
    write_app(&app, &plist(BUNDLE_ID, "abc123"));
    assert_eq!(
        app_check(&app, Some("abc123")).unwrap().status,
        CheckStatus::Ok
    );
    let stale = app_check(&app, Some("def456")).unwrap();
    assert_eq!(stale.status, CheckStatus::Warn);
    assert!(stale.summary.contains("abc123") && stale.summary.contains("def456"));
    write_app(&app, &plist("com.example.other", "abc123"));
    assert_eq!(
        app_check(&app, Some("abc123")).unwrap().status,
        CheckStatus::Warn
    );
}

#[cfg(unix)]
#[test]
fn the_place_of_the_app_before_its_new_name_is_seen_to() {
    use crate::upkeep::uninstall::plan_uninstall;

    let d = tempfile::tempdir().unwrap();
    let e = env(d.path());
    std::fs::create_dir_all(install_layout(&e).daemon_dir.join("abc123")).unwrap();
    let app = app_path(&e);
    let old = old_app_path(&app);
    write_app(&app, &plist(BUNDLE_ID, "abc123"));
    std::os::unix::fs::symlink("Quoll.app", &old).unwrap();
    let status = || app_check(&app, Some("abc123")).unwrap().status;
    assert_eq!(status(), CheckStatus::Ok, "a link is no second app");
    let plan = plan_uninstall(&e, false, true);
    assert!(plan.remove.contains(&old) && plan.remove.contains(&app));

    std::fs::remove_file(&old).unwrap();
    write_app(&old, &plist(BUNDLE_ID, "abc123"));
    assert_eq!(status(), CheckStatus::Warn, "two apps");
}
