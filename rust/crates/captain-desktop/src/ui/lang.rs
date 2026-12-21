//! Chinese or English. Chinese unless the person picks English in the 语言 Language menu: the
//! app was written in Chinese and that is what its person reads. The choice lives in
//! `<captain home>/desktop-language.json`.
//!
//! Every label is written as a pair at its call site, `tr!("计划", "Plan")` or
//! `trf!("{n} 个任务", "{n} tasks")`, so a string and its translation are read and changed
//! together. The choice is a process-wide atomic rather than a GPUI global because data layers
//! that build text (notices, report rows) have no `App` at hand. Text the daemon or an agent
//! wrote (task titles, asks, plans) is shown as written.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    Zh,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Lang {
    const fn code(self) -> u8 {
        match self {
            Self::Zh => 0,
            Self::En => 1,
        }
    }
}

/// The language labels are drawn in now.
#[must_use]
pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == Lang::En.code() {
        Lang::En
    } else {
        Lang::Zh
    }
}

#[must_use]
pub fn is_en() -> bool {
    current() == Lang::En
}

/// Changes the language for every label drawn from now on. Tests leave it alone: they run in
/// parallel in one process and assert Chinese text; [`pick_for`] covers the choice.
pub fn set_current(lang: Lang) {
    CURRENT.store(lang.code(), Ordering::Relaxed);
}

/// What `tr!` expands to.
#[must_use]
pub fn pick(zh: &'static str, en: &'static str) -> &'static str {
    pick_for(current(), zh, en)
}

#[must_use]
pub const fn pick_for(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    language: Lang,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-language.json")
}

/// A missing or unreadable file means the default, Chinese.
#[must_use]
pub fn load(file: &Path) -> Lang {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map_or_else(Lang::default, |s| s.language)
}

/// Best effort: a read-only home only costs the next start the choice.
pub fn save(file: &Path, language: Lang) {
    if let Ok(text) = serde_json::to_string(&Saved { language }) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod live {
    use std::path::PathBuf;

    use gpui_kit::{App, Global};

    use super::{Lang, load, save, set_current};

    struct File(PathBuf);

    impl Global for File {}

    /// Reads the saved choice and applies it before the first window draws.
    pub fn install(file: PathBuf, cx: &mut App) {
        set_current(load(&file));
        cx.set_global(File(file));
    }

    /// Redraws every window in `lang` and keeps the choice for the next start.
    pub fn set(lang: Lang, cx: &mut App) {
        if let Some(f) = cx.try_global::<File>() {
            save(&f.0, lang);
        }
        set_current(lang);
        cx.refresh_windows();
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use live::{install, set};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_chinese_and_round_trips() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let f = path(dir.path());
        assert_eq!(load(&f), Lang::Zh);
        for l in [Lang::En, Lang::Zh] {
            save(&f, l);
            assert_eq!(load(&f), l);
        }
        std::fs::write(&f, "{\"language\":\"fr\"}").unwrap_or(());
        assert_eq!(load(&f), Lang::Zh);
    }

    #[test]
    fn picks_by_language() {
        assert_eq!(pick_for(Lang::Zh, "计划", "Plan"), "计划");
        assert_eq!(pick_for(Lang::En, "计划", "Plan"), "Plan");
        assert_eq!(current(), Lang::Zh);
        assert_eq!(tr!("计划", "Plan"), "计划");
        let n = 3;
        assert_eq!(trf!("{n} 个任务", "{n} tasks"), "3 个任务");
        assert_eq!(trf!("{} 个", "{} items", n + 1), "4 个");
    }
}
