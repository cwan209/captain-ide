//! The app around the frame: native menus (the Edit menu makes ⌘C/⌘V/⌘Z work in every text
//! field, as macOS users expect), ⌘N, ⌘K, ⌘J, ⇧⌘R, quit, the 显示 menu (text size; dark, light or follow macOS), the
//! 语言 menu (Chinese, English or follow macOS), and the window keeping its place between runs.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction, Window, actions};

use crate::ui::appearance::{self, Appearance};
use crate::ui::language::{self, Language};
use crate::ui::text_size;
use crate::views::home::{quit, shell as terminal};
use crate::{t, tf};

use super::nav::{self, GoBack, GoForward, GoHome};
use super::routes::Route;
use super::task_keys::{LastTask, TaskAbove, TaskBelow};
use super::window_keys;

actions!(
    captain,
    [
        NewTask,
        Search,
        Settings,
        SwitchTerminal,
        ToggleTerminal,
        Quit,
        ReportProblem,
        DarkMode,
        LightMode,
        SystemMode,
        LargerText,
        SmallerText,
        NormalText,
        Chinese,
        English,
        SystemLanguage
    ]
);

#[cfg(target_os = "macos")]
pub const KEYS: [&str; 6] = ["cmd-n", "cmd-k", "cmd-q", "cmd-,", "cmd-j", "cmd-shift-r"];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 6] = [
    "ctrl-n",
    "ctrl-k",
    "ctrl-q",
    "ctrl-,",
    "ctrl-j",
    "ctrl-shift-r",
];

/// Text size. The key that types `+` is `=` without Shift; the menu shows the last one bound. ⌘0 is
/// Home here, so the normal size is ⌥⌘0.
#[cfg(target_os = "macos")]
pub const SIZE_KEYS: [&str; 4] = ["cmd-=", "cmd-+", "cmd--", "cmd-alt-0"];
#[cfg(not(target_os = "macos"))]
pub const SIZE_KEYS: [&str; 4] = ["ctrl-=", "ctrl-+", "ctrl--", "ctrl-alt-0"];

/// Menus, app-level keys and their handlers. Call after `nav::install`.
pub fn install(cx: &mut App) {
    crate::ui::parts::enter_presses(cx);
    cx.bind_keys([
        KeyBinding::new(KEYS[0], NewTask, None),
        KeyBinding::new(KEYS[1], Search, None),
        KeyBinding::new(KEYS[2], Quit, None),
        KeyBinding::new(KEYS[3], Settings, None),
        KeyBinding::new(KEYS[4], SwitchTerminal, None),
        KeyBinding::new(KEYS[5], ReportProblem, None),
        KeyBinding::new(SIZE_KEYS[0], LargerText, None),
        KeyBinding::new(SIZE_KEYS[1], LargerText, None),
        KeyBinding::new(SIZE_KEYS[2], SmallerText, None),
        KeyBinding::new(SIZE_KEYS[3], NormalText, None),
        KeyBinding::new(terminal::KEY, ToggleTerminal, None),
    ]);
    nav::on_page_key(cx, |_: &NewTask, cx| nav::go(Route::NewTask, cx));
    nav::on_page_key(cx, |_: &Settings, cx| nav::go(Route::Settings, cx));
    cx.on_action(|_: &SwitchTerminal, cx| crate::views::captain::mode::ask(cx));
    cx.on_action(|_: &Quit, cx| quit::ask_first(|cx| cx.quit(), cx));
    cx.on_action(|_: &DarkMode, cx| choose(Appearance::Dark, cx));
    cx.on_action(|_: &LightMode, cx| choose(Appearance::Light, cx));
    cx.on_action(|_: &SystemMode, cx| choose(Appearance::System, cx));
    cx.on_action(|_: &LargerText, cx| resize(text_size::larger, cx));
    cx.on_action(|_: &SmallerText, cx| resize(text_size::smaller, cx));
    cx.on_action(|_: &NormalText, cx| resize(|_| text_size::NORMAL, cx));
    cx.on_action(|_: &Chinese, cx| speak(Language::Chinese, cx));
    cx.on_action(|_: &English, cx| speak(Language::English, cx));
    cx.on_action(|_: &SystemLanguage, cx| speak(Language::System, cx));
    cx.on_action(|_: &ToggleTerminal, cx| in_window(cx, terminal::toggle));
    cx.on_action(|_: &Search, cx| in_window(cx, super::palette::open));
    cx.on_action(|_: &ReportProblem, cx| in_window(cx, crate::views::problems::compose::open));
    window_keys::install(cx);
    set_menus(cx);
}

/// Runs `f` in the front window; the first one when none is active (headless tests, a just-opened
/// app).
fn in_window(cx: &mut App, f: fn(&mut Window, &mut App)) {
    super::main_window::show(cx);
    if let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) {
        // Deferred: the key that fired this is still being handled inside that window.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| f(window, cx));
        });
    }
}

fn choose(a: Appearance, cx: &mut App) {
    appearance::set(a, cx);
    // The tick in the 显示 menu moves with the choice.
    set_menus(cx);
}

fn resize(step: fn(u16) -> u16, cx: &mut App) {
    text_size::set(step(text_size::current(cx)), cx);
    // The menu says the size.
    set_menus(cx);
}

fn speak(l: Language, cx: &mut App) {
    language::set(l, cx);
    // The menus are in the language too, and the tick moves.
    set_menus(cx);
}

fn set_menus(cx: &mut App) {
    let now = appearance::current(cx);
    let lang = language::current(cx);
    let size = text_size::current(cx);
    cx.set_menus([
        Menu::new("Quoll").items(
            [
                MenuItem::action(t!("设置…", "Settings…"), Settings),
                MenuItem::action(t!("报告问题…", "Report a Problem…"), ReportProblem),
                MenuItem::separator(),
            ]
            .into_iter()
            .chain(window_keys::hiding())
            .chain([
                MenuItem::separator(),
                MenuItem::action(t!("退出 Quoll", "Quit Quoll"), Quit),
            ]),
        ),
        Menu::new(t!("编辑", "Edit")).items([
            MenuItem::os_action(t!("撤销", "Undo"), Undo, OsAction::Undo),
            MenuItem::os_action(t!("重做", "Redo"), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t!("剪切", "Cut"), Cut, OsAction::Cut),
            MenuItem::os_action(t!("复制", "Copy"), Copy, OsAction::Copy),
            MenuItem::os_action(t!("粘贴", "Paste"), Paste, OsAction::Paste),
            MenuItem::os_action(t!("全选", "Select All"), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(t!("前往", "Go")).items([
            MenuItem::action(t!("主页", "Home"), GoHome),
            MenuItem::action(t!("后退", "Back"), GoBack),
            MenuItem::action(t!("前进", "Forward"), GoForward),
            MenuItem::separator(),
            MenuItem::action(t!("上一个任务", "Task Above"), TaskAbove),
            MenuItem::action(t!("下一个任务", "Task Below"), TaskBelow),
            MenuItem::action(t!("刚才看的任务", "Last Viewed Task"), LastTask),
            MenuItem::action(t!("搜索任务…", "Search Tasks…"), Search),
            MenuItem::action(t!("新任务…", "New Task…"), NewTask),
        ]),
        Menu::new(t!("显示", "View")).items([
            MenuItem::action(
                t!("切换 Quoll 对话 / 终端", "Switch Quoll Chat / Terminal"),
                SwitchTerminal,
            ),
            MenuItem::action(
                t!("打开 / 收起终端", "Show or Hide Terminal"),
                ToggleTerminal,
            ),
            MenuItem::separator(),
            MenuItem::action(t!("放大文字", "Larger Text"), LargerText)
                .disabled(text_size::larger(size) == size),
            MenuItem::action(t!("缩小文字", "Smaller Text"), SmallerText)
                .disabled(text_size::smaller(size) == size),
            MenuItem::action(
                tf!("默认大小（现在 {size}%）", "Default Size (now {size}%)"),
                NormalText,
            )
            .disabled(size == text_size::NORMAL),
            MenuItem::separator(),
            MenuItem::action(t!("深色", "Dark"), DarkMode).checked(now == Appearance::Dark),
            MenuItem::action(t!("浅色", "Light"), LightMode).checked(now == Appearance::Light),
            MenuItem::action(t!("跟随系统", "Follow System"), SystemMode)
                .checked(now == Appearance::System),
        ]),
        // Each language named in itself, so a person who cannot read the other one finds theirs.
        Menu::new(t!("语言", "Language")).items([
            MenuItem::action("中文", Chinese).checked(lang == Language::Chinese), // lang: as-is
            MenuItem::action("English", English).checked(lang == Language::English),
            MenuItem::action(t!("跟随系统", "Follow System"), SystemLanguage)
                .checked(lang == Language::System),
        ]),
        window_keys::menu(),
    ]);
}
