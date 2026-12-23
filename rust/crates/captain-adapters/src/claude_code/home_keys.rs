//! The keys and sign-ins in the person's home that a [`Confine::Personal`] agent may not read.
//! Only what is secret: a signed `git commit` also reads files beside the key, and with those
//! closed every commit in a repository that wants signatures failed and asked for a card (12/23).
//! The signing itself is done by the ssh or gpg agent, which the key never leaves.
//!
//! [`Confine::Personal`]: crate::types::Confine::Personal

use std::path::Path;

/// Closed to commands and to the Read tool.
const CLOSED: [&str; 8] = [
    ".aws",
    ".config/gcloud",
    ".azure",
    ".okta",
    ".vault-token",
    ".gnupg/private-keys-v1.d",
    ".gnupg/openpgp-revocs.d",
    ".gnupg/secring.gpg",
];

/// What `git` over ssh reads in `.ssh` besides public keys; the agent socket stands in for the
/// private ones.
const SSH_OPEN: [&str; 3] = ["known_hosts", "config", "allowed_signers"];

/// The names `ssh-keygen` gives a private key.
const SSH_KEYS: [&str; 6] = [
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
];

/// Each one becomes a rule of the sandbox; Claude's own list stops there too.
const MAX_PUBLIC_KEYS: usize = 100;

fn in_home(home: &str, rel: &str) -> String {
    format!("{}/{rel}", home.trim_end_matches('/'))
}

/// The names in `~/.ssh` that `keep` accepts, in order.
fn ssh_names(home: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(Path::new(home).join(".ssh"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| keep(n))
        .collect();
    names.sort();
    names
}

/// Paths no command may read: all of `.ssh`, of which [`open_to_commands`] is let through.
pub fn closed_to_commands(home: &str) -> Vec<String> {
    std::iter::once(".ssh")
        .chain(CLOSED)
        .map(|p| in_home(home, p))
        .collect()
}

/// By name and not as `*.pub`: the sandbox of Linux takes no patterns.
pub fn open_to_commands(home: &str) -> Vec<String> {
    let public = ssh_names(home, |n| {
        Path::new(n).extension().is_some_and(|e| e == "pub")
    });
    SSH_OPEN
        .into_iter()
        .map(str::to_owned)
        .chain(public.into_iter().take(MAX_PUBLIC_KEYS))
        .map(|n| in_home(home, &format!(".ssh/{n}")))
        .collect()
}

/// Permission rules for the Read tool. Claude refuses a command that names such a file too, whatever
/// the sandbox opens: so no `id_*`, which would take the public keys along (2.1.357).
pub fn read_rules(home: &str) -> Vec<String> {
    let mut keys = ssh_names(home, |n| {
        n.starts_with("id_")
            && Path::new(n).extension().is_none_or(|e| e != "pub")
            && !n.contains(['*', '?', '[', '(', ')', '\\'])
    });
    keys.extend(SSH_KEYS.map(str::to_owned));
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .map(|n| format!(".ssh/{n}"))
        .chain(CLOSED.into_iter().map(|p| match p {
            ".vault-token" | ".gnupg/secring.gpg" => p.to_owned(),
            dir => format!("{dir}/**"),
        }))
        .map(|p| format!("Read(/{})", in_home(home, &p)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_keys_are_open_and_private_ones_closed() {
        let dir = std::env::temp_dir().join(format!("captain-home-keys-{}", std::process::id()));
        let home = dir.to_str().unwrap();
        std::fs::create_dir_all(dir.join(".ssh")).unwrap();
        for f in ["id_work", "id_work.pub", "deploy.pub", "deploy", "config"] {
            std::fs::write(dir.join(".ssh").join(f), "x").unwrap();
        }
        let at = |n: &str| format!("{home}/.ssh/{n}");
        assert_eq!(
            open_to_commands(home),
            [
                "known_hosts",
                "config",
                "allowed_signers",
                "deploy.pub",
                "id_work.pub"
            ]
            .map(at)
        );
        assert!(closed_to_commands(home).contains(&format!("{home}/.ssh")));
        let rules = read_rules(home);
        std::fs::remove_dir_all(&dir).unwrap();
        let rule = |n: &str| rules.contains(&format!("Read(/{})", at(n)));
        assert!(rule("id_work") && rule("id_ed25519"));
        assert!(
            !rules
                .iter()
                .any(|r| r.contains(".pub") || r.contains("id_*"))
        );
    }

    #[test]
    fn of_gnupg_only_the_private_keys_are_closed() {
        let closed = closed_to_commands("/Users/l/");
        assert!(closed.contains(&"/Users/l/.gnupg/private-keys-v1.d".to_owned()));
        assert!(!closed.contains(&"/Users/l/.gnupg".to_owned()));
        assert!(
            read_rules("/Users/l")
                .contains(&"Read(//Users/l/.gnupg/private-keys-v1.d/**)".to_owned())
        );
    }
}
