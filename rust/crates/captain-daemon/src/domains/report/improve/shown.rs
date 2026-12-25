//! A fact in the few words a person reads as evidence. The model gets the whole of it, with
//! commands; unfolded under a finding that was several screens nobody read (Mac mini 12/25).

use super::super::hints::Lang;
use super::gather::one_line;
use crate::domains::text::clip;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    zh: String,
    en: String,
}

impl Shown {
    pub fn new(zh: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }

    /// Words of an agent or the person: as they are.
    pub fn quoted(text: &str) -> Self {
        Self::new(text, text)
    }

    #[must_use]
    pub fn pick(&self, lang: Lang) -> String {
        match lang {
            Lang::Zh => self.zh.clone(),
            Lang::En => self.en.clone(),
        }
    }
}

/// In whole units, in Chinese and in English.
#[must_use]
pub fn long(ms: u64) -> (String, String) {
    match ms / 1000 {
        s @ 0..90 => (format!("{s} 秒"), format!("{s} seconds")),
        s => {
            let min = (s + 30) / 60;
            (format!("{min} 分钟"), format!("{min} minutes"))
        }
    }
}

/// A check that failed: the task, and the verifier's own first sentence. Its card opens with an
/// English headline (`verify::service::headline`) and ends with a list of every criterion.
#[must_use]
pub fn check_failed(title: &str, body: &str) -> Shown {
    let said = match body.strip_prefix("Verification of ") {
        Some(rest) => rest
            .strip_prefix(&format!("\"{title}\""))
            .unwrap_or(rest)
            .split_once(':')
            .map_or("", |(_, said)| said),
        None => body,
    };
    let said = said.split("\n- [").next().unwrap_or(said);
    let (title, said) = (clip(title, 40), one_line(said, 90));
    if said.is_empty() {
        return Shown::new(
            format!("「{title}」验收没过"),
            format!("“{title}” failed its check"),
        );
    }
    Shown::new(
        format!("「{title}」验收没过：{said}"),
        format!("“{title}” failed its check: {said}"),
    )
}

/// A kind of command that several agents ran. "× 50" was read as fifty commands, and the time as
/// all to be saved.
#[must_use]
pub fn repeated(name: &str, runs: usize, ms: u64) -> Shown {
    let (zh, en) = long(ms);
    Shown::new(
        format!("{runs} 次 agent 运行用到 {name}，共 {zh}，包括看和判断的时间"),
        format!("{name} in {runs} agent runs, {en} in all, looking and judging included"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_leaves_out_headline_and_list() {
        let body = "Verification of \"Sign in: time\" partial (4/5):\nSigning out checks nobody.\n- [pass] one\n- [fail] two";
        let shown = check_failed("Sign in: time", body);
        assert_eq!(
            shown.pick(Lang::En),
            "“Sign in: time” failed its check: Signing out checks nobody."
        );
        assert_eq!(
            shown.pick(Lang::Zh),
            "「Sign in: time」验收没过：Signing out checks nobody."
        );
        let bare = check_failed("a", "Verification of \"a\" fail");
        assert_eq!(bare.pick(Lang::Zh), "「a」验收没过");
    }
}
