//! What is wrong with `~/.captain/config.json`. The daemon leaves out what it cannot read and says
//! so in its log only, so `capi doctor` and the app's settings page ask here. Its sections are read
//! in captain-daemon (`agent_setup`, `workspace_config`, `browser`, `trials`).

use serde_json::{Map, Value};

/// Sections the daemon and the app read.
const SECTIONS: [&str; 10] = [
    "agents",
    "browser",
    "editor",
    "git",
    "mcp",
    "replyStyle",
    "setup",
    "terminal",
    "trials",
    "verify",
];

/// Settings with a fixed set of values.
const CHOICES: [(&str, &str, &[&str]); 4] = [
    ("agents", "permissionMode", &["auto", "acceptEdits"]),
    ("agents", "workerLimits", &["personal", "auto", "sandbox"]),
    ("git", "integration", &["tree", "direct"]),
    ("git", "pullRequest", &["draft", "ready", "off"]),
];

const SWITCHES: [(&str, &str); 2] = [("agents", "loadUserSettings"), ("agents", "userMcp")];

const AGENTS: [&str; 4] = [
    "loadUserSettings",
    "permissionMode",
    "userMcp",
    "workerLimits",
];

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
            Self::Value { key, .. } => key.starts_with("agents"),
        }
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
    if let Some(Value::Object(agents)) = obj.get("agents") {
        out.extend(
            agents
                .keys()
                .filter(|k| !AGENTS.contains(&k.as_str()))
                .map(|k| Problem::Unknown(format!("agents.{k}"))),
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
        let all = r#"{"agents":{"permissionMode":"acceptEdits","workerLimits":"sandbox","userMcp":false},
            "git":{"integration":"direct","pullRequest":"off"},"editor":"zed","browser":{},"trials":{},
            "verify":{},"setup":{},"mcp":{"servers":{}},"replyStyle":{},"terminal":{}}"#;
        assert_eq!(problems(all), []);
        assert_eq!(problems("{}"), []);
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
