//! Chinese or English for the app's own words (Luke 12/21). English unless the person picks
//! otherwise (Luke 12/24; it was Chinese before). The choice lives in
//! `<captain home>/desktop-language.json`; `System` takes macOS's first preferred language.
//!
//! Every page reads the language through [`english`], a process-wide flag, rather than through
//! `cx`: labels are built in plain functions (models, tests, menus) that have no `App` at hand.
//! Text written next to the code with [`crate::t!`] / [`crate::tf!`] keeps both languages in one
//! place, so a new label cannot ship in one language only. What people or agents wrote (task
//! titles, asks, comments) is shown as written: only the app's own words switch.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use super::saved;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Chinese,
    #[default]
    English,
    System,
}

impl Language {
    /// Whether this choice shows English, given macOS's preferred language (`zh-Hans-CN`,
    /// `en-AU`, …). Anything that is not Chinese reads English: it is the only other language.
    #[must_use]
    pub fn is_english(self, system_locale: Option<&str>) -> bool {
        match self {
            Self::Chinese => false,
            Self::English => true,
            Self::System => {
                !system_locale.is_some_and(|l| l.to_ascii_lowercase().starts_with("zh"))
            }
        }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

thread_local! {
    static THIS_THREAD: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the app speaks English now. The app calls [`apply`] before it shows anything; the flag
/// starts as Chinese for the headless tests, which never do and read the Chinese labels.
#[must_use]
pub fn english() -> bool {
    THIS_THREAD
        .with(Cell::get)
        .unwrap_or_else(|| ENGLISH.load(Ordering::Relaxed))
}

/// Tests: makes this thread read English (`Some(true)`), Chinese, or the app's flag (`None`).
/// Tests run in parallel in one process, so flipping the app-wide flag would race their asserts;
/// a headless GPUI test renders on its own thread, so this reaches its pages too.
pub fn set_for_this_thread(english: Option<bool>) {
    THIS_THREAD.with(|c| c.set(english));
}

/// Makes `choice` the language every label reads from now on.
pub fn apply(choice: Language) {
    let locale = sys_locale::get_locale();
    ENGLISH.store(choice.is_english(locale.as_deref()), Ordering::Relaxed);
}

#[derive(Serialize, Deserialize)]
struct Saved {
    language: Language,
    /// What the choice came to here. The daemon has its agents write to the person in it
    /// (`captain-daemon/src/domains/app_language.rs`) and cannot tell what `System` is.
    #[serde(default)]
    shows: Option<Shows>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shows {
    En,
    Zh,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-language.json")
}

/// A missing or unreadable file means the default, English.
#[must_use]
pub fn load(file: &Path) -> Language {
    saved::read::<Saved>(file).map_or_else(Language::default, |s| s.language)
}

/// Best effort: a read-only home only costs the next start the choice.
pub fn save(file: &Path, language: Language) {
    let english = language.is_english(sys_locale::get_locale().as_deref());
    let shows = Some(if english { Shows::En } else { Shows::Zh });
    saved::write(file, &Saved { language, shows });
}

/// "3 个文件" / "3 files" / "1 file".
#[must_use]
pub fn files(n: u64) -> String {
    if n == 1 {
        crate::tf!("{n} 个文件", "{n} file")
    } else {
        crate::tf!("{n} 个文件", "{n} files")
    }
}

/// The app's own words in both languages: `t!("新任务", "New task")` is a `&'static str`.
#[macro_export]
macro_rules! t {
    ($zh:literal, $en:literal $(,)?) => {
        if $crate::ui::language::english() {
            $en
        } else {
            $zh
        }
    };
}

/// [`t!`] with `format!` arguments: `tf!("{n} 个任务", "{n} tasks")` is a `String`. Each side
/// names the values it shows, as `format!` does.
#[macro_export]
macro_rules! tf {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::ui::language::english() {
            format!($en $(, $arg)*)
        } else {
            format!($zh $(, $arg)*)
        }
    };
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod choice {
    use std::path::PathBuf;

    use gpui_kit::{App, Global};

    use super::{Language, load, save};

    /// Set again on every switch, so a view can `observe_global::<Switched>` and rebuild what it
    /// built once in the old language (input placeholders, rendered plans, ended-run lines).
    #[derive(Debug, Default)]
    pub struct Switched;

    impl Global for Switched {}

    /// The person's choice and where it is kept.
    struct Choice {
        current: Language,
        file: PathBuf,
    }

    impl Global for Choice {}

    /// The UI kit has words of its own: "Added file" on a diff, "Copy" in a text box's menu.
    fn apply(choice: Language) {
        super::apply(choice);
        gpui_kit::component::set_locale(if super::english() { "en" } else { "zh-CN" });
    }

    /// Reads the saved choice and applies it. Call before the first window opens.
    pub fn install(file: PathBuf, cx: &mut App) {
        let current = load(&file);
        // Every start, for the daemon: a home without the file leaves the agents guessing the
        // language, and macOS may speak another one since `System` was saved.
        save(&file, current);
        apply(current);
        cx.set_global(Choice { current, file });
    }

    /// The choice in effect; the default before [`install`] (headless tests).
    #[must_use]
    pub fn current(cx: &App) -> Language {
        cx.try_global::<Choice>()
            .map_or_else(Language::default, |c| c.current)
    }

    /// Switches every window now and keeps the choice for the next start. The frame rebuilds its
    /// pages on [`Switched`], so text a page built once follows too.
    pub fn set(language: Language, cx: &mut App) {
        if let Some(c) = cx.try_global::<Choice>() {
            save(&c.file, language);
        }
        if cx.has_global::<Choice>() {
            cx.global_mut::<Choice>().current = language;
        }
        apply(language);
        cx.set_global(Switched);
        cx.refresh_windows();
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use choice::{Switched, current, install, set};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_english_and_round_trips() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let f = path(dir.path());
        assert_eq!(load(&f), Language::English);
        for l in [Language::English, Language::System, Language::Chinese] {
            save(&f, l);
            assert_eq!(load(&f), l);
            let shows = saved::read::<Saved>(&f).and_then(|s| s.shows);
            assert!(shows.is_some(), "the daemon reads it");
        }
        // As apps before 12/24 saved it.
        std::fs::write(&f, "{\"language\":\"chinese\"}").unwrap_or(());
        assert_eq!(load(&f), Language::Chinese);
        std::fs::write(&f, "{\"language\":\"klingon\"}").unwrap_or(());
        assert_eq!(load(&f), Language::English);
    }

    #[test]
    fn system_follows_macos_first_language() {
        assert!(!Language::System.is_english(Some("zh-Hans-CN")));
        assert!(!Language::System.is_english(Some("zh_TW")));
        assert!(Language::System.is_english(Some("en-AU")));
        assert!(Language::System.is_english(Some("fr-FR")));
        assert!(Language::System.is_english(None));
        assert!(Language::English.is_english(Some("zh-CN")));
        assert!(!Language::Chinese.is_english(Some("en-US")));
    }

    #[test]
    fn macros_pick_by_language() {
        let n = 3;
        set_for_this_thread(Some(false));
        assert_eq!(t!("新任务", "New task"), "新任务");
        assert_eq!(tf!("{n} 个任务", "{n} tasks"), "3 个任务");
        set_for_this_thread(Some(true));
        assert_eq!(t!("新任务", "New task"), "New task");
        assert_eq!(tf!("{} 个任务", "{} tasks", n + 1), "4 tasks");
        set_for_this_thread(None);
    }
}
