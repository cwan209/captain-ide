//! What is wrong with `~/.captain/config.json`. The daemon leaves out what it cannot read and says
//! so in its log only, so `capi doctor` and the app's settings page ask here. Its sections are read
//! in captain-daemon (`agent_setup`, `workspace_config`, `browser`, `trials`).

use serde_json::{Map, Value};

/// Sections the daemon and the app read.
const SECTIONS: [&str; 12] = [
    "agents",
    "browser",
    "editor",
    "git",
    "lessons",
    "mcp",
    "notifications",
    "replyStyle",
    "setup",
    "terminal",
    "trials",
    "verify",
];

/// Settings with a fixed set of values.
const CHOICES: [(&str, &str, &[&str]); 5] = [
    ("agents", "permissionMode", &["auto", "acceptEdits"]),
    ("agents", "workerLimits", &["personal", "auto", "sandbox"]),
    ("git", "integration", &["tree", "direct"]),
    ("git", "pullRequest", &["draft", "ready", "off"]),
    ("replyStyle", "language", &["zh", "en"]),
];

const SWITCHES: [(&str, &str); 7] = [
    ("agents", "loadUserSettings"),
    ("agents", "userMcp"),
    ("browser", "headed"),
    ("lessons", "enabled"),
    ("notifications", "whenClosed"),
    ("replyStyle", "enabled"),
    ("setup", "auto"),
];

/// Sections that count as not written when one thing in them is wrong. With `git`, `verify` and
/// `trials` the work itself waits instead, and `agents` turns stricter.
const DEFAULTED: [&str; 6] = [
    "browser",
    "lessons",
    "notifications",
    "replyStyle",
    "setup",
    "terminal",
];

/// The names a section knows. The daemon leaves out a whole section for one it does not know,
/// except in `agents`.
const KEYS: [(&str, &[&str]); 10] = [
    (
        "agents",
        &[
            "loadUserSettings",
            "models",
            "permissionMode",
            "userMcp",
            "workerLimits",
        ],
    ),
    (
        "browser",
        &["headed", "chrome", "maxRunning", "idleMinutes"],
    ),
    ("git", &["integration", "pullRequest"]),
    ("lessons", &["enabled"]),
    ("notifications", &["whenClosed"]),
    (
        "replyStyle",
        &[
            "enabled",
            "roles",
            "language",
            "maxChars",
            "forbid",
            "cooldownMin",
        ],
    ),
    ("setup", &["auto", "repos"]),
    ("terminal", &["keyframeEveryMin"]),
    (
        "trials",
        &[
            "defaultPreset",
            "presets",
            "dailyBudgetUsd",
            "agentMaxBudgetUsd",
        ],
    ),
    ("verify", &["commands", "repos", "all"]),
];

/// Settings of one kind of value, and how that kind is called.
type Kind = (&'static str, &'static str, &'static str, fn(&Value) -> bool);
const KINDS: [Kind; 13] = [
    (
        "agents",
        "models",
        "{\"leader\" | \"worker\" | \"verifier\": \"model\"}",
        is_models,
    ),
    ("trials", "agentMaxBudgetUsd", "a number", Value::is_number),
    ("trials", "dailyBudgetUsd", "a number", Value::is_number),
    ("verify", "commands", "[\"command\", …]", is_commands),
    ("verify", "all", "[\"repository\", …]", is_commands),
    (
        "verify",
        "repos",
        "{\"repository\": [\"command\", …]}",
        is_repos,
    ),
    (
        "setup",
        "repos",
        "{\"repository\": [\"command\", …]}",
        is_repos,
    ),
    ("browser", "chrome", "\"/path/to/chrome\"", Value::is_string),
    ("browser", "maxRunning", "a whole number", Value::is_u64),
    ("browser", "idleMinutes", "a number", Value::is_number),
    ("replyStyle", "maxChars", "a whole number", Value::is_u64),
    ("replyStyle", "cooldownMin", "a number", Value::is_number),
    ("terminal", "keyframeEveryMin", "0 – 1440", |v| {
        v.as_f64().is_some_and(|m| (0.0..=1440.0).contains(&m))
    }),
];

fn is_repos(v: &Value) -> bool {
    v.as_object().is_some_and(|o| o.values().all(is_commands))
}

fn is_models(v: &Value) -> bool {
    let role = |k: &str| ["leader", "worker", "verifier"].contains(&k);
    v.as_object()
        .is_some_and(|o| o.iter().all(|(k, v)| role(k) && v.is_string()))
}

fn is_commands(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not a JSON object: nothing in the file applies.
    Unreadable(String),
    /// A name nothing reads, most likely a typo.
    Unknown(String),
    /// A value the daemon refuses; its whole section is then left out.
    Value {
        key: String,
        value: String,
        allowed: Vec<&'static str>,
    },
}

impl Problem {
    /// Whether agents now run with the stricter `acceptEdits` and `sandbox`, whatever the file
    /// says: the daemon does that when it cannot read `agents`.
    #[must_use]
    pub fn makes_agents_strict(&self) -> bool {
        match self {
            Self::Unreadable(_) => true,
            Self::Unknown(_) => false,
            Self::Value { key, .. } => key.starts_with("agents") && key != "agents.models",
        }
    }

    /// The section that is at its defaults because of this, whatever else the file says in it.
    #[must_use]
    pub fn defaults_apply(&self) -> Option<&str> {
        let (Self::Unknown(key) | Self::Value { key, .. }) = self else {
            return None;
        };
        let section = key.split('.').next()?;
        DEFAULTED.contains(&section).then_some(section)
    }
}

#[must_use]
pub fn problems(raw: &str) -> Vec<Problem> {
    let obj = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return vec![Problem::Unreadable("not a JSON object".to_owned())],
        Err(e) => return vec![Problem::Unreadable(e.to_string())],
    };
    let mut out: Vec<Problem> = obj
        .keys()
        .filter(|k| !SECTIONS.contains(&k.as_str()))
        .map(|k| Problem::Unknown(k.clone()))
        .collect();
    for (section, known) in KEYS {
        let own = match obj.get(section) {
            Some(Value::Object(own)) => own,
            None | Some(Value::Null) => continue,
            Some(v) => {
                out.push(Problem::Value {
                    key: section.to_owned(),
                    value: v.to_string(),
                    allowed: vec!["{…}"],
                });
                continue;
            }
        };
        out.extend(
            own.keys()
                .filter(|k| !known.contains(&k.as_str()))
                .map(|k| Problem::Unknown(format!("{section}.{k}"))),
        );
    }
    for (section, key, allowed) in CHOICES {
        out.extend(refused(&obj, section, key, allowed, |v| {
            v.as_str().is_some_and(|s| allowed.contains(&s))
        }));
    }
    for (section, key) in SWITCHES {
        out.extend(refused(
            &obj,
            section,
            key,
            &["true", "false"],
            Value::is_boolean,
        ));
    }
    for (section, key, kind, fits) in KINDS {
        out.extend(refused(&obj, section, key, &[kind], fits));
    }
    out
}

fn refused(
    obj: &Map<String, Value>,
    section: &str,
    key: &str,
    allowed: &[&'static str],
    fits: impl Fn(&Value) -> bool,
) -> Option<Problem> {
    let v = obj.get(section)?.get(key).filter(|v| !v.is_null())?;
    (!fits(v)).then(|| Problem::Value {
        key: format!("{section}.{key}"),
        value: v.to_string(),
        allowed: allowed.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn good_settings_have_no_problem() {
        let all = r#"{"agents":{"permissionMode":"acceptEdits","workerLimits":"sandbox","userMcp":false,"models":{"worker":"codex"}},
            "git":{"integration":"direct","pullRequest":"off"},"editor":"zed","browser":{},"trials":{},
            "verify":{},"setup":{},"mcp":{"servers":{}},"replyStyle":{},"terminal":{},
            "notifications":{"whenClosed":false}}"#;
        assert_eq!(problems(all), []);
        assert_eq!(problems("{}"), []);
    }

    #[test]
    fn a_name_or_kind_the_daemon_drops_a_section_for_is_named() {
        let p = problems(
            r#"{"git":{"pullRequest":"off","integraton":"tree"},"verify":{"commands":"npm test"},
                "trials":{"dailyBudgetUsd":"5"}}"#,
        );
        let said = format!("{p:?}");
        assert_eq!(p.len(), 3, "{said}");
        for key in ["git.integraton", "verify.commands", "trials.dailyBudgetUsd"] {
            assert!(said.contains(key), "{said}");
        }
        assert!(!p.iter().any(Problem::makes_agents_strict));
        let good =
            r#"{"verify":{"commands":["a"],"repos":{"app":["b"]}},"trials":{"dailyBudgetUsd":5}}"#;
        assert_eq!(problems(good), []);
    }

    #[test]
    fn a_wrong_value_that_puts_its_section_at_the_defaults_is_named() {
        for (raw, key) in [
            (r#"{"browser":{"headed":"no"}}"#, "browser.headed"),
            (r#"{"browser":{"maxRunning":2.5}}"#, "browser.maxRunning"),
            (r#"{"browser":{"idle":5}}"#, "browser.idle"),
            (r#"{"setup":{"auto":"off"}}"#, "setup.auto"),
            (r#"{"setup":{"repos":{"a":"make"}}}"#, "setup.repos"),
            (
                r#"{"terminal":{"keyframeEveryMin":5000}}"#,
                "terminal.keyframeEveryMin",
            ),
            (
                r#"{"replyStyle":{"maxChars":"long"}}"#,
                "replyStyle.maxChars",
            ),
        ] {
            let p = problems(raw);
            assert_eq!(p.len(), 1, "{raw}: {p:?}");
            assert!(format!("{p:?}").contains(key), "{raw}: {p:?}");
            assert_eq!(p[0].defaults_apply(), key.split('.').next(), "{raw}");
        }
        let good = r#"{"browser":{"headed":false,"maxRunning":2,"idleMinutes":0.5,"chrome":"/c"},
            "setup":{"auto":false,"repos":{"a":["make"]}},"terminal":{"keyframeEveryMin":0},
            "replyStyle":{"enabled":true,"maxChars":null,"language":"zh","cooldownMin":5}}"#;
        assert_eq!(problems(good), []);
        let git = problems(r#"{"git":{"pullRequest":"no"}}"#);
        assert_eq!(git[0].defaults_apply(), None);
    }

    #[test]
    fn a_role_nobody_has_is_named_and_makes_nobody_strict() {
        let p = problems(r#"{"agents":{"models":{"planner":"opus"}}}"#);
        assert!(matches!(p.as_slice(), [Problem::Value { key, .. }] if key == "agents.models"));
        assert!(!p[0].makes_agents_strict());
    }

    #[test]
    fn a_section_that_is_no_section_is_named() {
        let p = problems(r#"{"agents":5,"git":null,"verify":["npm test"]}"#);
        let keys: Vec<_> = p
            .iter()
            .map(|p| match p {
                Problem::Value { key, .. } => key.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(keys, ["agents", "verify"]);
        assert!(p[0].makes_agents_strict());
    }

    #[test]
    fn a_wrong_value_a_typo_and_a_stray_comma_are_named() {
        let p = problems(r#"{"agents":{"permissionMode":"yolo","model":"x"},"agnets":{}}"#);
        assert_eq!(
            p,
            [
                Problem::Unknown("agnets".into()),
                Problem::Unknown("agents.model".into()),
                Problem::Value {
                    key: "agents.permissionMode".into(),
                    value: "\"yolo\"".into(),
                    allowed: vec!["auto", "acceptEdits"],
                }
            ]
        );
        assert!(p.iter().any(Problem::makes_agents_strict));
        assert!(!p[0].makes_agents_strict());
        let broken = problems(r#"{"agents":{},}"#);
        assert!(matches!(broken.as_slice(), [Problem::Unreadable(_)]));
        assert!(broken[0].makes_agents_strict());
    }
}
