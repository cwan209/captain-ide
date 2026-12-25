//! A fact in the few words a person reads as evidence. The model gets the whole of it, with
//! commands; unfolded under a finding that was several screens nobody read (Mac mini 12/25).

use super::super::hints::Lang;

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
