//! Where an installed Captain lives (§7.8), and the checks every upkeep command shares.
//!
//! v2 keeps the TS install layout so an existing install can be updated in place and doctor and
//! uninstall recognise both: builds under `$CAPTAIN_HOME/daemon/<hash>/` (each with `BUILD_HASH`,
//! `bin/capi` and the `install.sh` that installs it), `daemon/current` → the live one, and a shim
//! `~/.local/bin/capi` that execs `daemon/current/bin/capi`. A v2 build has no `node` or
//! `node_modules`; `runtime/` (the pinned Node) is a TS leftover uninstall still removes.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use captain_protocol::{CaptainError, ErrorCode};
use ed25519_dalek::{Signature, VerifyingKey};

use super::Env;

/// The command name on PATH. `cap` was the old one; uninstall and doctor still look for its shim.
pub const CLI_NAME: &str = "capi";
pub const LEGACY_CLI_NAMES: [&str; 1] = ["cap"];

pub const REPO: &str = "cwan209/captain-ide";

/// Release signing key (offline Ed25519, §7.8), SPKI DER in base64. Must equal PUBKEY in
/// `scripts/install.sh` and `RELEASE_PUBKEY` in `packages/cli`; a test checks both. Changing it is a
/// security-relevant change.
pub const RELEASE_PUBKEY: &str = "MCowBQYDK2VwAyEAJppXOyCRttCcuD5FHUOU2jbYEpNFksr2cMW1wBEEgNU=";

/// SPKI DER of an Ed25519 key is this 12-byte header and the 32-byte key.
pub(crate) const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallLayout {
    pub home: PathBuf,
    pub daemon_dir: PathBuf,
    /// `daemon/current`, a symlink to `daemon/<hash>`.
    pub current: PathBuf,
    pub runtime_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub shim: PathBuf,
}

fn user_home(env: &Env) -> PathBuf {
    env.get("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// `CAPTAIN_HOME`, else `~/.captain` (`~/.captain-dev` with `CAPTAIN_DEV=1`), made absolute.
#[must_use]
pub fn captain_home(env: &Env) -> PathBuf {
    let home = env.captain_home();
    std::path::absolute(&home).unwrap_or(home)
}

#[must_use]
pub fn install_layout(env: &Env) -> InstallLayout {
    let home = captain_home(env);
    let bin_dir = user_home(env).join(".local").join("bin");
    InstallLayout {
        daemon_dir: home.join("daemon"),
        current: home.join("daemon").join("current"),
        runtime_dir: home.join("runtime"),
        shim: bin_dir.join(CLI_NAME),
        bin_dir,
        home,
    }
}

/// Release tag (`v0.2.0`) a release build writes next to `BUILD_HASH` (scripts/release/build-rust.ts),
/// inside the signed tarball, so self-update can tell an older build from a newer one. Builds from
/// before it, and local builds, have none.
pub const VERSION_FILE: &str = "VERSION";
/// `darwin-arm64`: the platform the tarball was built for, as in [`asset_name`].
pub const PLATFORM_FILE: &str = "PLATFORM";
/// The newest database schema the build opens (`21`), so self-update can refuse one that would not
/// start on this home's database. Releases up to v0.3.2 have none.
pub const SCHEMA_FILE: &str = "SCHEMA";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledBuild {
    pub dir: PathBuf,
    pub hash: String,
    /// The installed release's tag, `None` for a build without a `VERSION` file.
    pub version: Option<String>,
}

/// A one-line file of a build (`BUILD_HASH`, `VERSION`, `PLATFORM`), trimmed; `None` when missing or
/// empty.
#[must_use]
pub fn read_build_file(dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(name)).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The installed build, or `None` when this is a checkout (no `daemon/current`).
#[must_use]
pub fn installed_build(l: &InstallLayout) -> Option<InstalledBuild> {
    let target = std::fs::read_link(&l.current).ok()?;
    let dir = l.daemon_dir.join(target);
    let hash = std::fs::read_to_string(dir.join("BUILD_HASH")).ok()?;
    Some(InstalledBuild {
        hash: hash.trim().to_owned(),
        version: read_build_file(&dir, VERSION_FILE),
        dir,
    })
}

/// A shim install.sh wrote, recognised by its content: it sets `CAPTAIN_HOME` and execs a `cap…`
/// inside some Captain home's `daemon/current/bin/`. Anything else with the same name belongs to
/// someone else and is left alone.
#[must_use]
pub fn is_our_shim(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    text.len() < 4096
        && text.lines().any(|line| {
            line.find("CAPTAIN_HOME=")
                .is_some_and(|i| line[i..].contains("/daemon/current/bin/cap"))
        })
}

/// Ed25519 over the tarball bytes; the signature file holds base64 (scripts/release/sign.ts).
#[must_use]
pub fn verify_tarball(tarball: &[u8], sig_base64: &str, pubkey_base64: &str) -> bool {
    let Ok(der) = STANDARD.decode(pubkey_base64.trim()) else {
        return false;
    };
    let Some(raw) = der.strip_prefix(&ED25519_SPKI_PREFIX) else {
        return false;
    };
    let Ok(raw) = <[u8; 32]>::try_from(raw) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&raw) else {
        return false;
    };
    let Ok(sig) = STANDARD.decode(sig_base64.trim()) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig) else {
        return false;
    };
    key.verify_strict(tarball, &sig).is_ok()
}

/// The key to check releases with. Black-box tests sign with a throwaway key and say so with the
/// same two variables install.sh honours; a real install never sets them.
#[must_use]
pub fn release_pubkey(env: &Env) -> String {
    if env.get("CAPTAIN_INSTALL_TEST") == Some("1")
        && let Some(k) = env
            .get("CAPTAIN_INSTALL_TEST_PUBKEY")
            .filter(|k| !k.is_empty())
    {
        return k.to_owned();
    }
    RELEASE_PUBKEY.to_owned()
}

/// `captain-darwin-arm64.tar.gz`: Node's platform and arch names, as the TS releases used.
#[must_use]
pub fn asset_name() -> String {
    format!("captain-{}.tar.gz", platform())
}

/// `darwin-arm64`, `linux-x64`: this machine in the release's names.
#[must_use]
pub fn platform() -> String {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{platform}-{arch}")
}

/// self-update and uninstall change the person's install, so only the person runs them. They work
/// without the daemon, so its permission table (§10.4) cannot refuse them; refuse here when the
/// caller is an agent run. The sandbox (§22.2) is the real boundary; this keeps an agent from
/// doing it by accident.
pub fn refuse_for_agents(env: &Env, command: &str) -> Result<(), CaptainError> {
    if env.get("CAPTAIN_RUN_ID").is_some() {
        return Err(CaptainError::new(
            ErrorCode::Forbidden,
            format!("{CLI_NAME} {command} is for the person, not for agent runs"),
        )
        .with_hint("ask the person to run it in their own terminal"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn layout_follows_home_and_dev() {
        let l = install_layout(&env(&[("HOME", "/u")]));
        assert_eq!(l.home, PathBuf::from("/u/.captain"));
        assert_eq!(l.shim, PathBuf::from("/u/.local/bin/capi"));
        assert_eq!(l.current, PathBuf::from("/u/.captain/daemon/current"));
        let l = install_layout(&env(&[("HOME", "/u"), ("CAPTAIN_DEV", "1")]));
        assert_eq!(l.home, PathBuf::from("/u/.captain-dev"));
        let l = install_layout(&env(&[("HOME", "/u"), ("CAPTAIN_HOME", "/x/h")]));
        assert_eq!(l.home, PathBuf::from("/x/h"));
    }

    #[test]
    fn pubkey_matches_install_sh_and_the_ts_cli() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let sh = std::fs::read_to_string(root.join("scripts/install.sh")).unwrap();
        assert!(
            sh.contains(&format!("PUBKEY='{RELEASE_PUBKEY}'"))
                || sh.contains(&format!("PUBKEY=\"{RELEASE_PUBKEY}\""))
                || sh.contains(RELEASE_PUBKEY)
        );
        let ts = std::fs::read_to_string(root.join("packages/cli/src/local/layout.ts")).unwrap();
        assert!(ts.contains(&format!("RELEASE_PUBKEY = '{RELEASE_PUBKEY}'")));
    }

    #[test]
    fn signatures_from_a_throwaway_key() {
        use ed25519_dalek::{Signer, SigningKey};
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let mut der = ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(sk.verifying_key().as_bytes());
        let pubkey = STANDARD.encode(der);
        let sig = STANDARD.encode(sk.sign(b"tarball").to_bytes());
        assert!(verify_tarball(b"tarball", &format!("{sig}\n"), &pubkey));
        assert!(!verify_tarball(b"tarbalL", &sig, &pubkey));
        assert!(!verify_tarball(b"tarball", &sig, RELEASE_PUBKEY));
        assert!(!verify_tarball(b"tarball", "not base64!", &pubkey));
        let e = env(&[
            ("CAPTAIN_INSTALL_TEST", "1"),
            ("CAPTAIN_INSTALL_TEST_PUBKEY", &pubkey),
        ]);
        assert_eq!(release_pubkey(&e), pubkey);
        assert_eq!(
            release_pubkey(&env(&[("CAPTAIN_INSTALL_TEST_PUBKEY", &pubkey)])),
            RELEASE_PUBKEY
        );
    }

    #[test]
    fn shims_are_recognised_by_content() {
        let d = tempfile::tempdir().unwrap();
        let ours = d.path().join("capi");
        std::fs::write(&ours, "#!/bin/sh\nCAPTAIN_HOME=\"/u/.captain\" exec \"/u/.captain/daemon/current/bin/capi\" \"$@\"\n").unwrap();
        assert!(is_our_shim(&ours));
        let theirs = d.path().join("other");
        std::fs::write(&theirs, "#!/bin/sh\nexec capi-something\n").unwrap();
        assert!(!is_our_shim(&theirs));
        assert!(!is_our_shim(&d.path().join("missing")));
    }

    #[test]
    fn agents_cannot_run_upkeep() {
        assert!(refuse_for_agents(&env(&[("CAPTAIN_RUN_ID", "r_1")]), "uninstall").is_err());
        assert!(refuse_for_agents(&env(&[]), "uninstall").is_ok());
    }

    #[test]
    fn installed_build_reads_current() {
        let d = tempfile::tempdir().unwrap();
        let e = env(&[("HOME", "/u"), ("CAPTAIN_HOME", d.path().to_str().unwrap())]);
        let l = install_layout(&e);
        assert_eq!(installed_build(&l), None);
        std::fs::create_dir_all(l.daemon_dir.join("abc123")).unwrap();
        std::fs::write(l.daemon_dir.join("abc123/BUILD_HASH"), "abc123\n").unwrap();
        std::os::unix::fs::symlink("abc123", &l.current).unwrap();
        let b = installed_build(&l).unwrap();
        assert_eq!(b.hash, "abc123");
        assert_eq!(b.dir, l.daemon_dir.join("abc123"));
        assert_eq!(b.version, None);
        std::fs::write(l.daemon_dir.join("abc123/VERSION"), "v0.2.0\n").unwrap();
        assert_eq!(
            installed_build(&l).unwrap().version.as_deref(),
            Some("v0.2.0")
        );
    }
}
