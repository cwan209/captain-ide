use super::*;
use semver::Version;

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

struct Releases(std::collections::HashMap<String, Vec<u8>>);
impl Fetch for Releases {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.0.get(url).cloned().ok_or_else(|| format!("404 {url}"))
    }
}

/// A Captain home whose `current` is build `old` (with `VERSION` when given), and a throwaway
/// release key the test env trusts.
struct Fx {
    d: tempfile::TempDir,
    sk: ed25519_dalek::SigningKey,
    env: Env,
}

fn fixture(installed_version: Option<&str>) -> Fx {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    let d = tempfile::tempdir().unwrap();
    let sk = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let mut der = super::super::layout::ED25519_SPKI_PREFIX.to_vec();
    der.extend_from_slice(sk.verifying_key().as_bytes());
    let pubkey = STANDARD.encode(der);
    let home = d.path().join("home").display().to_string();
    let env = Env::from_pairs([
        ("HOME", d.path().to_str().unwrap()),
        ("CAPTAIN_HOME", home.as_str()),
        ("CAPTAIN_INSTALL_TEST", "1"),
        ("CAPTAIN_INSTALL_TEST_PUBKEY", pubkey.as_str()),
    ]);
    let l = install_layout(&env);
    std::fs::create_dir_all(l.daemon_dir.join("old")).unwrap();
    std::fs::write(l.daemon_dir.join("old/BUILD_HASH"), "old").unwrap();
    if let Some(v) = installed_version {
        std::fs::write(l.daemon_dir.join("old/VERSION"), format!("{v}\n")).unwrap();
    }
    std::os::unix::fs::symlink("old", &l.current).unwrap();
    Fx { d, sk, env }
}

impl Fx {
    fn home(&self) -> PathBuf {
        install_layout(&self.env).home
    }

    /// A signed tarball of build `hash` with these extra files; its install.sh lists what sits
    /// next to the tarball it was given. Returns the tarball bytes and the base64 signature.
    fn release(&self, hash: &str, files: &[(&str, &str)]) -> (Vec<u8>, String) {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        use ed25519_dalek::Signer;
        let src = self.d.path().join(format!("src-{hash}"));
        let top = src.join(format!("captain-{hash}"));
        std::fs::create_dir_all(&top).unwrap();
        std::fs::write(top.join("BUILD_HASH"), format!("{hash}\n")).unwrap();
        std::fs::write(
            top.join("install.sh"),
            "ls \"$(dirname \"$2\")\" > \"$CAPTAIN_HOME/seen\"\n",
        )
        .unwrap();
        for (name, text) in files {
            std::fs::write(top.join(name), text).unwrap();
        }
        let tgz = self.d.path().join(format!("{hash}.tgz"));
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(&src)
            .arg(format!("captain-{hash}"))
            .status()
            .unwrap();
        assert!(ok.success());
        let bytes = std::fs::read(&tgz).unwrap();
        let sig = STANDARD.encode(self.sk.sign(&bytes).to_bytes());
        (bytes, sig)
    }

    /// The release as a file with its `.sig` next to it, for `--from`.
    fn release_file(&self, hash: &str, files: &[(&str, &str)]) -> PathBuf {
        let (bytes, sig) = self.release(hash, files);
        let path = self.d.path().join(format!("{hash}.tar.gz"));
        std::fs::write(&path, bytes).unwrap();
        std::fs::write(self.d.path().join(format!("{hash}.tar.gz.sig")), sig).unwrap();
        path
    }

    fn run(&self, fetch: &dyn Fetch, args: &[&str]) -> Result<Outcome, CaptainError> {
        let args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
        let opts = parse(&args).unwrap();
        let mut say = |_: &str| {};
        run(
            &opts,
            &mut Deps {
                env: &self.env,
                fetch,
                live_runs: &|| 0,
                macos: false,
                dry_run: false,
                say: &mut say,
            },
        )
    }

    fn ran_install_sh(&self) -> bool {
        let seen = self.home().join("seen");
        let ran = seen.exists();
        let _ = std::fs::remove_file(seen);
        ran
    }
}

fn no_network() -> Releases {
    Releases(std::collections::HashMap::new())
}

fn release_urls(tag: &str, bytes: Vec<u8>, sig: String) -> Vec<(String, Vec<u8>)> {
    let base = format!("https://github.com/{REPO}/releases/download/{tag}");
    let asset = asset_name();
    vec![
        (format!("{base}/{asset}"), bytes),
        (format!("{base}/{asset}.sig"), sig.into_bytes()),
    ]
}

/// The start of a database file with this `user_version`.
fn database(fx: &Fx, schema: i32) {
    let mut header = b"SQLite format 3\0".to_vec();
    header.resize(60, 0);
    header.extend(schema.to_be_bytes());
    std::fs::write(fx.home().join("captain.db"), header).unwrap();
}

#[test]
fn a_build_that_cannot_open_the_database_is_refused_with_the_way_back() {
    let fx = fixture(Some("v0.4.0"));
    let back = |tarball: &Path| {
        let from = tarball.to_str().unwrap();
        fx.run(&no_network(), &["--from", from, "--allow-downgrade"])
    };
    let backups = fx.home().join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    for name in [
        "captain-v19-premigrate-20261201T000000Z.db",
        "captain-v20-premigrate-20261210T000000Z.db",
        "captain-v21-premigrate-20261220T000000Z.db",
        "captain-20261221T000000Z.db",
    ] {
        std::fs::write(backups.join(name), b"").unwrap();
    }
    // Known by its version (from before the SCHEMA file), and by the file.
    let released = fx.release_file("b031", &[("VERSION", "v0.3.1\n")]);
    let marked = fx.release_file("b20", &[("VERSION", "v0.3.9\n"), ("SCHEMA", "20\n")]);
    database(&fx, 22);
    for tarball in [&released, &marked] {
        let e = back(tarball).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert!(e.body.message.contains("v22") && e.body.message.contains("v20"));
        let hint = e.body.hint.unwrap();
        assert!(hint.contains("captain-v20-premigrate"), "{hint}");
        assert!(hint.contains("captain.db-wal"), "{hint}");
    }
    // The older database is in place, as the hint says.
    database(&fx, 20);
    assert!(matches!(back(&released).unwrap(), Outcome::Updated { .. }));
    // Not a database, or a build nothing is known of: as before.
    database(&fx, 22);
    let unknown = fx.release_file("bpre", &[("VERSION", "v0.3.2-main.1\n")]);
    back(&unknown).unwrap();
}

#[test]
fn a_failed_download_says_how_to_upgrade_without_one() {
    let fx = fixture(Some("v0.3.0"));
    let hint = |args: &[&str]| fx.run(&no_network(), args).unwrap_err().body.hint.unwrap();
    // Listing the releases fails, then downloading a named one does.
    for hint in [hint(&[]), hint(&["--version", "v0.4.0"])] {
        assert!(
            hint.contains(".sig") && hint.contains("upgrade --from"),
            "{hint}"
        );
    }
}

#[test]
fn an_older_signed_build_is_refused_unless_allow_downgrade() {
    let fx = fixture(Some("v0.3.0"));
    let older = fx.release_file("b2", &[("VERSION", "v0.2.0\n")]);
    let from = older.to_str().unwrap();
    let e = fx.run(&no_network(), &["--from", from]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Conflict);
    assert!(
        e.body.message.contains("v0.2.0") && e.body.message.contains("v0.3.0"),
        "{e:?}"
    );
    assert!(
        e.body
            .hint
            .as_deref()
            .unwrap_or_default()
            .contains("--allow-downgrade")
    );
    assert!(!fx.ran_install_sh());

    let out = fx
        .run(&no_network(), &["--from", from, "--allow-downgrade"])
        .unwrap();
    assert!(
        matches!(out, Outcome::Updated { ref to, .. } if to == "b2"),
        "{out:?}"
    );
    assert!(fx.ran_install_sh());

    // Newer goes through without the flag; a prerelease of the installed version does not.
    let newer = fx.release_file("b4", &[("VERSION", "v0.4.0-pre.1\n")]);
    assert!(
        fx.run(&no_network(), &["--from", newer.to_str().unwrap()])
            .is_ok()
    );
    let pre = fx.release_file("b3p", &[("VERSION", "v0.3.0-pre.9\n")]);
    let e = fx
        .run(&no_network(), &["--from", pre.to_str().unwrap()])
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Conflict);
}

#[test]
fn an_unversioned_build_cannot_replace_a_versioned_install_without_the_flag() {
    let fx = fixture(Some("v0.3.0"));
    let bare = fx.release_file("dev", &[]);
    let from = bare.to_str().unwrap();
    let e = fx.run(&no_network(), &["--from", from]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Conflict);
    assert!(!fx.ran_install_sh());
    assert!(
        fx.run(&no_network(), &["--from", from, "--allow-downgrade"])
            .is_ok()
    );

    // An install from before VERSION takes any signed build, as before.
    let legacy = fixture(None);
    let bare = legacy.release_file("dev", &[]);
    assert!(
        legacy
            .run(&no_network(), &["--from", bare.to_str().unwrap()])
            .is_ok()
    );
}

#[test]
fn the_same_version_is_already_installed() {
    let fx = fixture(Some("v0.3.0"));
    let same = fx.release_file("rebuilt", &[("VERSION", "v0.3.0\n")]);
    let out = fx
        .run(&no_network(), &["--from", same.to_str().unwrap()])
        .unwrap();
    assert_eq!(out, Outcome::AlreadyCurrent("old".into()));
    assert!(!fx.ran_install_sh());
}

#[test]
fn a_build_for_another_platform_is_refused() {
    let fx = fixture(Some("v0.3.0"));
    let other = fx.release_file(
        "b4",
        &[("VERSION", "v0.4.0\n"), ("PLATFORM", "plan9-mips\n")],
    );
    let from = other.to_str().unwrap();
    for args in [
        vec!["--from", from],
        vec!["--from", from, "--allow-downgrade", "--force"],
    ] {
        let e = fx.run(&no_network(), &args).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Validation);
        assert!(e.body.message.contains("plan9-mips"), "{e:?}");
    }
    assert!(!fx.ran_install_sh());
    let here = fx.release_file("b5", &[("VERSION", "v0.4.0\n"), ("PLATFORM", &platform())]);
    assert!(
        fx.run(&no_network(), &["--from", here.to_str().unwrap()])
            .is_ok()
    );
}

#[test]
fn bad_tags_are_refused_before_any_download() {
    let fx = fixture(Some("v0.3.0"));
    for tag in ["../../evil", "v1?x", ""] {
        let e = fx.run(&no_network(), &["--version", tag]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Validation, "{tag}");
    }
    // A tag from the release list is checked the same way.
    let list =
        serde_json::json!([{ "tag_name": "v9.0.0/../x", "draft": false, "prerelease": false }]);
    let fetch = Releases(
        [(
            format!("https://api.github.com/repos/{REPO}/releases?per_page=100"),
            list.to_string().into_bytes(),
        )]
        .into_iter()
        .collect(),
    );
    // Not semver, so it is not even a candidate.
    let out = fx.run(&fetch, &[]).unwrap();
    assert_eq!(out, Outcome::AlreadyCurrent("old".into()));
}

#[test]
fn an_older_version_tag_is_refused_before_the_download() {
    let fx = fixture(Some("v0.3.0"));
    let e = fx.run(&no_network(), &["--version", "v0.2.0"]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Conflict);
    // With the flag it downloads (and here finds nothing).
    let e = fx
        .run(&no_network(), &["--version", "v0.2.0", "--allow-downgrade"])
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
}

#[test]
fn a_release_whose_tarball_is_another_version_is_refused() {
    // A tampered release list or a re-labelled release: the tag says newer, the signed file
    // says older.
    let fx = fixture(Some("v0.3.0"));
    let (bytes, sig) = fx.release("b2", &[("VERSION", "v0.2.0\n")]);
    let list = serde_json::json!([
        { "tag_name": "v0.4.0", "draft": false, "prerelease": false },
        { "tag_name": "v0.3.0", "draft": false, "prerelease": false },
    ]);
    let mut urls = release_urls("v0.4.0", bytes, sig);
    urls.push((
        format!("https://api.github.com/repos/{REPO}/releases?per_page=100"),
        list.to_string().into_bytes(),
    ));
    let fetch = Releases(urls.into_iter().collect());
    for args in [&[][..], &["--allow-downgrade"][..]] {
        let e = fx.run(&fetch, args).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Validation);
        assert!(
            e.body.message.contains("v0.4.0 carries a build of v0.2.0"),
            "{e:?}"
        );
    }
    assert!(!fx.ran_install_sh());
}

#[test]
fn the_latest_newer_release_is_installed_and_nothing_when_none_is_newer() {
    let fx = fixture(Some("v0.3.0-pre.1"));
    let (bytes, sig) = fx.release("b3p2", &[("VERSION", "v0.3.0-pre.2\n")]);
    let list = serde_json::json!([
        { "tag_name": "v0.3.0-pre.2", "draft": false, "prerelease": true },
        { "tag_name": "v0.3.0-pre.1", "draft": false, "prerelease": true },
        { "tag_name": "v0.2.0", "draft": false, "prerelease": false },
    ]);
    let mut urls = release_urls("v0.3.0-pre.2", bytes, sig);
    urls.push((
        format!("https://api.github.com/repos/{REPO}/releases?per_page=100"),
        list.to_string().into_bytes(),
    ));
    let fetch = Releases(urls.into_iter().collect());
    let out = fx.run(&fetch, &[]).unwrap();
    assert!(
        matches!(out, Outcome::Updated { ref to, .. } if to == "b3p2"),
        "{out:?}"
    );

    let newest = fixture(Some("v0.3.0-pre.2"));
    assert_eq!(
        newest.run(&fetch, &[]).unwrap(),
        Outcome::AlreadyCurrent("old".into())
    );
    assert!(!newest.ran_install_sh());
}

/// A v2 install.sh verifies `<tarball>.sshsig` with ssh-keygen: the update must hand it over.
#[test]
fn hands_both_signatures_to_install_sh() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use ed25519_dalek::{Signer, SigningKey};
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let env_home = home.display().to_string();
    // A signed release whose install.sh lists what sits next to the tarball it was given.
    let src = d.path().join("src/captain-new");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("BUILD_HASH"), "new\n").unwrap();
    std::fs::write(
        src.join("install.sh"),
        "ls \"$(dirname \"$2\")\" > \"$CAPTAIN_HOME/seen\"\n",
    )
    .unwrap();
    let tgz = d.path().join("r.tgz");
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(&tgz)
        .arg("-C")
        .arg(d.path().join("src"))
        .arg("captain-new")
        .status()
        .unwrap();
    assert!(ok.success());
    let bytes = std::fs::read(&tgz).unwrap();
    let sk = SigningKey::from_bytes(&[9u8; 32]);
    let mut der = super::super::layout::ED25519_SPKI_PREFIX.to_vec();
    der.extend_from_slice(sk.verifying_key().as_bytes());
    let pubkey = STANDARD.encode(der);
    let sig = STANDARD.encode(sk.sign(&bytes).to_bytes());
    let base = format!("https://github.com/{REPO}/releases/download/v9");
    let asset = asset_name();
    let fetch = Releases(
        [
            (format!("{base}/{asset}"), bytes),
            (format!("{base}/{asset}.sig"), sig.into_bytes()),
            (format!("{base}/{asset}.sshsig"), b"SSHSIG".to_vec()),
        ]
        .into_iter()
        .collect(),
    );
    let env = Env::from_pairs([
        ("HOME", d.path().to_str().unwrap()),
        ("CAPTAIN_HOME", env_home.as_str()),
        ("CAPTAIN_INSTALL_TEST", "1"),
        ("CAPTAIN_INSTALL_TEST_PUBKEY", pubkey.as_str()),
    ]);
    let l = install_layout(&env);
    std::fs::create_dir_all(l.daemon_dir.join("old")).unwrap();
    std::fs::write(l.daemon_dir.join("old/BUILD_HASH"), "old").unwrap();
    std::os::unix::fs::symlink("old", &l.current).unwrap();
    let opts = parse(&["--version".into(), "v9".into()]).unwrap();
    let mut said = Vec::new();
    let mut say = |s: &str| said.push(s.to_owned());
    let mut deps = Deps {
        env: &env,
        fetch: &fetch,
        live_runs: &|| 0,
        macos: false,
        dry_run: false,
        say: &mut say,
    };
    let out = run(&opts, &mut deps).unwrap();
    assert!(matches!(out, Outcome::Updated { .. }), "{out:?}");
    let seen = std::fs::read_to_string(home.join("seen")).unwrap();
    let names: Vec<&str> = seen.lines().collect();
    assert!(names.contains(&"captain.tar.gz.sig"), "{names:?}");
    assert!(names.contains(&"captain.tar.gz.sshsig"), "{names:?}");
}

/// A build from main carries no VERSION: the last release must not replace it when it is older.
#[test]
fn a_main_build_is_not_replaced_by_an_older_release() {
    let fx = fixture(None);
    let (bytes, sig) = fx.release("rel2", &[("VERSION", "v0.2.0\n")]);
    let list = serde_json::json!([{ "tag_name": "v0.2.0", "draft": false, "prerelease": false }]);
    let compare = format!("https://api.github.com/repos/{REPO}/compare/v0.2.0...old");
    let with = |status: &str| {
        let mut urls = release_urls("v0.2.0", bytes.clone(), sig.clone());
        urls.push((
            format!("https://api.github.com/repos/{REPO}/releases?per_page=100"),
            list.to_string().into_bytes(),
        ));
        urls.push((
            compare.clone(),
            format!("{{\"status\":\"{status}\"}}").into_bytes(),
        ));
        Releases(urls.into_iter().collect())
    };
    // "old" is not hex: refused unless the person asks for it.
    let e = fx.run(&with("ahead"), &[]).unwrap_err();
    assert!(e.body.message.contains("not a commit"), "{e:?}");
    assert!(!fx.ran_install_sh());

    let l = install_layout(&fx.env);
    std::fs::write(l.daemon_dir.join("old/BUILD_HASH"), "abc123").unwrap();
    let compare = compare.replace("...old", "...abc123");
    let with = |status: &str| {
        let mut f = with(status);
        let body = f.0.remove(&compare.replace("...abc123", "...old")).unwrap();
        f.0.insert(compare.clone(), body);
        f
    };
    assert_eq!(
        fx.run(&with("ahead"), &[]).unwrap(),
        Outcome::AlreadyCurrent("abc123".into())
    );
    assert!(!fx.ran_install_sh());
    let out = fx.run(&with("behind"), &[]).unwrap();
    assert!(
        matches!(out, Outcome::Updated { ref to, .. } if to == "rel2"),
        "{out:?}"
    );
    assert!(fx.ran_install_sh());
}

#[test]
fn the_folder_of_a_killed_upgrade_goes_and_that_of_a_running_one_stays() {
    let d = tempfile::tempdir().unwrap();
    let mut gone = Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let of = |pid: u32| d.path().join(format!(".update.{pid}"));
    std::fs::create_dir(of(gone.id())).unwrap();
    std::fs::create_dir(of(std::process::id())).unwrap();
    std::fs::create_dir(d.path().join("daemon")).unwrap();
    remove_leftovers(d.path());
    assert!(!of(gone.id()).exists());
    assert!(of(std::process::id()).exists());
    assert!(d.path().join("daemon").exists());
}

#[test]
fn a_daemon_started_by_hand_is_named_as_still_on_the_old_build() {
    let fx = fixture(Some("v0.3.0"));
    let tgz = fx.release_file("new", &[("VERSION", "v0.4.0\n")]);
    let mut daemon = Command::new("sh")
        .args(["-c", "sleep 60; :", "capi", "daemon", "run"])
        .spawn()
        .unwrap();
    let pid = daemon.id().to_string();
    std::fs::write(fx.home().join(super::super::foreground::PID_FILE), &pid).unwrap();
    let opts = parse(&["--from".into(), tgz.display().to_string()]).unwrap();
    let said = |dry_run: bool| {
        let mut said = String::new();
        let mut say = |l: &str| said.push_str(l);
        let mut deps = Deps {
            env: &fx.env,
            fetch: &no_network(),
            live_runs: &|| 0,
            macos: false,
            dry_run,
            say: &mut say,
        };
        run(&opts, &mut deps).unwrap();
        said
    };
    let (dry, done) = (said(true), said(false));
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    assert!(
        dry.contains(&format!("(pid {pid}) is yours to restart")),
        "{dry}"
    );
    assert!(
        done.contains(&format!("(pid {pid}) still runs the previous build")),
        "{done}"
    );
}
