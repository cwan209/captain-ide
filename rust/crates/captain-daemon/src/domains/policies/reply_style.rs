//! Reply style check (§12): a Stop-time policy on `turn_ended.lastMessage`. It only reminds, never
//! blocks. Pure: the text and the rules in, the broken rules out.

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use crate::domains::nullable::Nullable;

/// `replyStyle` in config.json (§15). A bad regex fails the parse, like any other bad field.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplyStyleConfig {
    /// Default on, except in test mode, so other black-box cases see no reminders.
    pub enabled: Option<bool>,
    /// Whose replies are checked. Default Captain only: the person reads those.
    pub roles: Option<Vec<String>>,
    /// Language replies must be in. Left out or null: whatever the person writes in, unchecked. It
    /// was `zh` by default, so an English chat got a reminder to write Chinese after every English
    /// answer and Captain defended its English to the person (Luke 12/22).
    #[serde(default)]
    pub language: Nullable<Language>,
    /// Characters outside code blocks; null turns the check off. Default 1200.
    #[serde(default)]
    pub max_chars: Nullable<u32>,
    pub forbid: Option<Vec<ForbidConfig>>,
    /// At most one reminder per run this often, in minutes. Default 10.
    pub cooldown_min: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Zh,
    En,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForbidConfig {
    pub pattern: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ForbidRule {
    pub pattern: String,
    pub message: String,
    pub re: Regex,
}

#[derive(Debug, Clone)]
pub struct ReplyStyleRules {
    pub language: Option<Language>,
    pub max_chars: Option<u32>,
    pub forbid: Vec<ForbidRule>,
}

#[derive(Debug, Clone)]
pub struct ReplyStyleSettings {
    pub enabled: bool,
    pub roles: Vec<String>,
    pub cooldown_ms: i64,
    pub rules: ReplyStyleRules,
}

pub const DEFAULT_ROLES: [&str; 1] = ["captain"];
pub const DEFAULT_MAX_CHARS: u32 = 1200;
pub const DEFAULT_COOLDOWN_MIN: f64 = 10.0;
const ROLES: [&str; 5] = ["captain", "leader", "worker", "verifier", "user"];

/// The config with defaults filled in; `test` is the daemon's test mode. Forbid patterns use Rust
/// regex syntax (the TS daemon took JavaScript's): lookaround is not available.
pub fn resolve(cfg: Option<&ReplyStyleConfig>, test: bool) -> Result<ReplyStyleSettings, String> {
    let default = ReplyStyleConfig::default();
    let c = cfg.unwrap_or(&default);
    if c.max_chars == Nullable::Value(0) {
        return Err("replyStyle.maxChars: must be positive".into());
    }
    if let Some(cd) = c.cooldown_min
        && !(cd >= 0.0 && cd.is_finite())
    {
        return Err("replyStyle.cooldownMin: must be 0 or more".into());
    }
    let roles = c
        .roles
        .clone()
        .unwrap_or_else(|| DEFAULT_ROLES.iter().map(|s| (*s).to_owned()).collect());
    if let Some(bad) = roles.iter().find(|r| !ROLES.contains(&r.as_str())) {
        return Err(format!("replyStyle.roles: unknown role {bad}"));
    }
    let mut forbid = Vec::new();
    for f in c.forbid.iter().flatten() {
        if f.pattern.is_empty() || f.message.is_empty() {
            return Err("replyStyle.forbid: pattern and message must not be empty".into());
        }
        let re = Regex::new(&f.pattern).map_err(|e| {
            format!(
                "replyStyle.forbid: not a valid regular expression: {}: {e}",
                f.pattern
            )
        })?;
        forbid.push(ForbidRule {
            pattern: f.pattern.clone(),
            message: f.message.clone(),
            re,
        });
    }
    #[allow(clippy::cast_possible_truncation)]
    let cooldown_ms = (c.cooldown_min.unwrap_or(DEFAULT_COOLDOWN_MIN) * 60_000.0) as i64;
    Ok(ReplyStyleSettings {
        enabled: c.enabled.unwrap_or(!test),
        roles,
        cooldown_ms,
        rules: ReplyStyleRules {
            language: c.language.or(None),
            max_chars: c.max_chars.or(Some(DEFAULT_MAX_CHARS)),
            forbid,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Language,
    MaxChars,
    Forbid,
}

impl Rule {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Language => "language",
            Self::MaxChars => "maxChars",
            Self::Forbid => "forbid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    /// One line for the agent: what to do, and what the last reply did.
    pub detail: String,
}

/// Fewer Chinese characters plus other-script words than this: too short to judge the language.
pub const MIN_LANGUAGE_UNITS: usize = 12;

/// The patterns are constants that `constant_patterns_compile` checks; `None` would only mean a
/// typo there, and then the pattern matches nothing.
fn re(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

fn replace_all(re: Option<&Regex>, text: &str) -> String {
    re.map_or_else(
        || text.to_owned(),
        |r| r.replace_all(text, " ").into_owned(),
    )
}

fn count(re: Option<&Regex>, text: &str) -> usize {
    re.map_or(0, |r| r.find_iter(text).count())
}

// JavaScript's `\w`, `\d` and `\b` without the `u` flag are ASCII; so are these.
static INLINE_CODE: LazyLock<Option<Regex>> = LazyLock::new(|| re(r"`[^`\n]*`"));
static URL: LazyLock<Option<Regex>> = LazyLock::new(|| re(r"(?i)(?-u:\b)[a-z][a-z0-9+.\-]*://\S+"));
static TECH_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(
        r"[A-Za-z0-9_.~\-/@#:]*[0-9_/][A-Za-z0-9_.~\-/@#:]*|(?-u:\b)[A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)+(?-u:\b)",
    )
});
static HAN: LazyLock<Option<Regex>> = LazyLock::new(|| re(r"\p{Script=Han}"));
// Runs of letters that are not Chinese, Japanese or Korean: one per word.
static OTHER_WORD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(r"[\p{L}--[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]]+")
});

/// The reply without fenced code blocks (three or more backticks or tildes, closed by the same fence or the end of the
/// text): what length and forbidden patterns are measured on.
#[must_use]
pub fn without_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let open = [rest.find("```"), rest.find("~~~")]
            .into_iter()
            .flatten()
            .min();
        let Some(at) = open else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..at]);
        let fence_char = rest[at..].chars().next().unwrap_or('`');
        let len = rest[at..].chars().take_while(|c| *c == fence_char).count();
        let fence = &rest[at..at + len];
        let body = &rest[at + len..];
        match body.find(fence) {
            Some(close) => rest = &body[close + len..],
            None => return out,
        }
    }
}

/// Chinese characters and other-script words in the prose, ignoring code, URLs and paths.
#[must_use]
pub fn script_counts(text: &str) -> (usize, usize) {
    let prose = without_code_blocks(text);
    let prose = replace_all(INLINE_CODE.as_ref(), &prose);
    let prose = replace_all(URL.as_ref(), &prose);
    let prose = replace_all(TECH_TOKEN.as_ref(), &prose);
    (
        count(HAN.as_ref(), &prose),
        count(OTHER_WORD.as_ref(), &prose),
    )
}

/// A Chinese character counts about as much as an English word, so a Chinese reply with English
/// names in it (PR, Captain, sendToRun) still reads as Chinese.
fn language_violation(text: &str, language: Language) -> Option<Violation> {
    let (han, words) = script_counts(text);
    if han + words < MIN_LANGUAGE_UNITS {
        return None;
    }
    match language {
        Language::Zh if han < words => Some(Violation {
            rule: Rule::Language,
            detail: format!(
                "Write to the person in Chinese (中文). Your last reply was mostly in another language ({words} words vs {han} Chinese characters; code, paths and URLs don't count)."
            ),
        }),
        Language::En if words < han => Some(Violation {
            rule: Rule::Language,
            detail: format!(
                "Write to the person in English. Your last reply was mostly in Chinese ({han} Chinese characters vs {words} words; code, paths and URLs don't count)."
            ),
        }),
        _ => None,
    }
}

#[must_use]
pub fn check(text: &str, rules: &ReplyStyleRules) -> Vec<Violation> {
    let mut out = Vec::new();
    if let Some(lang) = rules.language
        && let Some(v) = language_violation(text, lang)
    {
        out.push(v);
    }
    let stripped = without_code_blocks(text);
    let prose = stripped.trim();
    if let Some(max) = rules.max_chars {
        let length = prose.chars().count();
        if length > max as usize {
            out.push(Violation {
                rule: Rule::MaxChars,
                detail: format!(
                    "Keep replies under {max} characters outside code blocks (the last one had {length}): give the gist and offer details on request."
                ),
            });
        }
    }
    for f in &rules.forbid {
        if f.re.is_match(prose) {
            out.push(Violation {
                rule: Rule::Forbid,
                detail: format!("{} (matched /{}/)", f.message, f.pattern),
            });
        }
    }
    out
}

/// How the reminder starts; the answer to it is recognised by this (no reminder for that turn).
pub const REMINDER_MARK: &str = "Reply style check on your last reply";

#[must_use]
pub fn reminder_text(violations: &[Violation]) -> String {
    let mut lines = vec![format!("{REMINDER_MARK} to the person:")];
    lines.extend(violations.iter().map(|v| format!("- {}", v.detail)));
    lines.push(
        "Follow these from now on. Do not resend or rewrite that reply or comment on this. If another message came with this one, answer that; otherwise answer with only \"ok\"."
            .into(),
    );
    lines.join("\n")
}

/// The same for Captain, under the person's next message. One line: Claude Code takes a typed
/// input of four lines or more as a paste.
#[must_use]
pub fn note_text(violations: &[Violation]) -> String {
    let details: Vec<&str> = violations.iter().map(|v| v.detail.as_str()).collect();
    format!(
        "Reply style, from this answer on: {} Answer the person's message above as usual and do not mention this note.",
        details.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> ReplyStyleRules {
        let zh = ReplyStyleConfig {
            language: Nullable::Value(Language::Zh),
            ..ReplyStyleConfig::default()
        };
        resolve(Some(&zh), false).unwrap().rules
    }

    #[test]
    fn constant_patterns_compile() {
        for p in [&*INLINE_CODE, &*URL, &*TECH_TOKEN, &*HAN, &*OTHER_WORD] {
            assert!(p.is_some());
        }
    }

    #[test]
    fn chinese_with_english_names_passes() {
        let t =
            "我已经把 PR 合并了，Captain 现在会把 sendToRun 的结果发给你，测试都通过了，请看一下。";
        assert!(check(t, &rules()).is_empty());
    }

    #[test]
    fn english_reply_flags_language() {
        let t = "I merged the pull request and every test passed, so the daemon now delivers the result to you.";
        let v = check(t, &rules());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, Rule::Language);
        assert!(v[0].detail.contains("Chinese (中文)"));
    }

    #[test]
    fn code_paths_and_urls_do_not_count() {
        let t = "已修好。\n```\nfn main() { println!(\"hello world this is a lot of english words here\"); }\n```\n见 https://example.com/some/long/path 和 packages/daemon/src/index.ts";
        assert!(check(t, &rules()).is_empty());
        let (han, words) = script_counts(t);
        assert_eq!(words, 0, "han={han}");
    }

    #[test]
    fn short_text_is_not_judged() {
        assert!(check("OK, done.", &rules()).is_empty());
    }

    #[test]
    fn unclosed_fence_runs_to_the_end() {
        assert_eq!(without_code_blocks("a ```x\ny"), "a ");
        assert_eq!(without_code_blocks("a ````x``` still````b"), "a b");
        assert_eq!(without_code_blocks("a ~~~x~~~ b"), "a  b");
    }

    #[test]
    fn max_chars_counts_code_points_outside_code() {
        let r = ReplyStyleRules {
            language: None,
            max_chars: Some(5),
            forbid: vec![],
        };
        assert!(check("你好你好你", &r).is_empty());
        let v = check("你好你好你好", &r);
        assert_eq!(v[0].rule, Rule::MaxChars);
        assert!(v[0].detail.contains("had 6"));
        assert!(check("你好\n```\nlong code block here\n```", &r).is_empty());
    }

    #[test]
    fn forbid_rules() {
        let cfg: ReplyStyleConfig = serde_json::from_value(serde_json::json!({
            "language": null, "maxChars": null,
            "forbid": [{"pattern": "—", "message": "No em-dashes"}]
        }))
        .unwrap();
        let s = resolve(Some(&cfg), false).unwrap();
        assert!(s.rules.language.is_none());
        let v = check("这样 — 那样", &s.rules);
        assert_eq!(v[0].detail, "No em-dashes (matched /—/)");
        let bad: ReplyStyleConfig = serde_json::from_value(
            serde_json::json!({"forbid": [{"pattern": "(", "message": "x"}]}),
        )
        .unwrap();
        assert!(resolve(Some(&bad), false).is_err());
    }

    #[test]
    fn defaults_and_test_mode() {
        let s = resolve(None, true).unwrap();
        assert!(!s.enabled);
        assert_eq!(s.rules.language, None);
        assert_eq!(s.roles, ["captain"]);
        assert_eq!(s.cooldown_ms, 600_000);
        assert_eq!(s.rules.max_chars, Some(1200));
        assert!(resolve(None, false).unwrap().enabled);
    }

    #[test]
    fn reminder() {
        let t = reminder_text(&[Violation {
            rule: Rule::Language,
            detail: "x".into(),
        }]);
        assert!(t.starts_with(REMINDER_MARK));
        assert!(t.contains("\n- x\n"));
        // The desktop chat leaves a bare "ok" out; a longer answer shows up as Captain's words.
        assert!(t.ends_with("only \"ok\"."));
        assert!(t.contains("If another message came with this one, answer that"));
    }

    #[test]
    fn captains_note_is_one_line_and_never_asks_for_only_ok() {
        let rules = resolve(None, false).unwrap().rules;
        let note = note_text(&check(&"word ".repeat(400), &rules));
        assert!(note.contains("under 1200 characters"), "{note}");
        assert!(!note.contains('\n') && !note.contains("\"ok\""), "{note}");
        assert!(!note.contains(REMINDER_MARK), "its turn is checked: {note}");
    }
}
