//! Every headless test of the app in one program. As a program per file, 60 of them each linked the
//! whole of GPUI, which took longer than running the tests, here and on the Mac mini.
//!
//! A new `tests/<name>.rs` is added below; `every_test_file_runs` fails until it is. Tests of all files
//! run in parallel in this process, so one that changes something app-wide (the language flag) or
//! measures time gets a `[[test]]` of its own in Cargo.toml instead.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
// Each file has its own copy of `support`, as when it was a program of its own.
#![allow(clippy::duplicate_mod)]

#[path = "appearance_ui.rs"]
mod appearance_ui;
#[path = "archive_page.rs"]
mod archive_page;
#[path = "archiving_plan_ui.rs"]
mod archiving_plan_ui;
#[path = "archiving_ui.rs"]
mod archiving_ui;
#[path = "artifacts_view.rs"]
mod artifacts_view;
#[path = "asks_many_ui.rs"]
mod asks_many_ui;
#[path = "asks_ui.rs"]
mod asks_ui;
#[path = "beside_ui.rs"]
mod beside_ui;
#[path = "captain_avatar_ui.rs"]
mod captain_avatar_ui;
#[path = "captain_focus_ui.rs"]
mod captain_focus_ui;
#[path = "captain_images_ui.rs"]
mod captain_images_ui;
#[path = "captain_mention_ui.rs"]
mod captain_mention_ui;
#[path = "captain_quote_ui.rs"]
mod captain_quote_ui;
#[path = "captain_read_ui.rs"]
mod captain_read_ui;
#[path = "captain_recall_ui.rs"]
mod captain_recall_ui;
#[path = "captain_run_keys_ui.rs"]
mod captain_run_keys_ui;
#[path = "captain_run_ui.rs"]
mod captain_run_ui;
#[path = "captain_scroll_ui.rs"]
mod captain_scroll_ui;
#[path = "captain_table_ui.rs"]
mod captain_table_ui;
#[path = "captain_thumb_ui.rs"]
mod captain_thumb_ui;
#[path = "check_ui.rs"]
mod check_ui;
#[path = "code_comments.rs"]
mod code_comments;
#[path = "code_inner.rs"]
mod code_inner;
#[path = "code_view.rs"]
mod code_view;
#[path = "connectors_ui.rs"]
mod connectors_ui;
#[path = "demo_ui.rs"]
mod demo_ui;
#[path = "english_ui.rs"]
mod english_ui;
#[path = "frame_ui.rs"]
mod frame_ui;
#[path = "held_ui.rs"]
mod held_ui;
#[path = "home_shell_ui.rs"]
mod home_shell_ui;
#[path = "home_ui.rs"]
mod home_ui;
#[path = "improve_ui.rs"]
mod improve_ui;
#[path = "launch_ui.rs"]
mod launch_ui;
#[path = "lessons_ui.rs"]
mod lessons_ui;
#[path = "newtask_ui.rs"]
mod newtask_ui;
#[path = "notify_ui.rs"]
mod notify_ui;
#[path = "pages_at_rest_ui.rs"]
mod pages_at_rest_ui;
#[path = "pr_buttons_ui.rs"]
mod pr_buttons_ui;
#[path = "pr_failed_ui.rs"]
mod pr_failed_ui;
#[path = "problems_send.rs"]
mod problems_send;
#[path = "problems_ui.rs"]
mod problems_ui;
#[path = "reader_ui.rs"]
mod reader_ui;
#[path = "reconnect_ui.rs"]
mod reconnect_ui;
#[path = "redraws_ui.rs"]
mod redraws_ui;
#[path = "repo_code_ui.rs"]
mod repo_code_ui;
#[path = "repo_ui.rs"]
mod repo_ui;
#[path = "report_costs_ui.rs"]
mod report_costs_ui;
#[path = "report_ui.rs"]
mod report_ui;
#[path = "result_ui.rs"]
mod result_ui;
#[path = "settings_ui.rs"]
mod settings_ui;
#[path = "sidebar_ui.rs"]
mod sidebar_ui;
#[path = "strip_ui.rs"]
mod strip_ui;
#[path = "tab_keys_ui.rs"]
mod tab_keys_ui;
#[path = "task_detail_ui.rs"]
mod task_detail_ui;
#[path = "task_files_ui.rs"]
mod task_files_ui;
#[path = "task_forms_ui.rs"]
mod task_forms_ui;
#[path = "task_keys_ui.rs"]
mod task_keys_ui;
#[path = "task_page_ui.rs"]
mod task_page_ui;
#[path = "task_prs_ui.rs"]
mod task_prs_ui;
#[path = "task_runs_ui.rs"]
mod task_runs_ui;
#[path = "task_shells_ui.rs"]
mod task_shells_ui;
#[path = "task_text_ui.rs"]
mod task_text_ui;
#[path = "term_ime_keys.rs"]
mod term_ime_keys;
#[path = "term_input.rs"]
mod term_input;
#[path = "term_pane.rs"]
mod term_pane;
#[path = "term_paste.rs"]
mod term_paste;
#[path = "term_select.rs"]
mod term_select;
#[path = "term_splits.rs"]
mod term_splits;
#[path = "text_size_ui.rs"]
mod text_size_ui;
#[path = "tray_ui.rs"]
mod tray_ui;
#[path = "tree_page.rs"]
mod tree_page;
#[path = "trial_ui.rs"]
mod trial_ui;
#[path = "web_ui.rs"]
mod web_ui;
#[path = "wiki_view.rs"]
mod wiki_view;
#[path = "work_code_ui.rs"]
mod work_code_ui;

/// Cargo no longer finds test files by itself (`autotests = false`): one left out would never run.
#[test]
fn every_test_file_runs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let here = include_str!("ui.rs");
    let manifest = include_str!("../Cargo.toml");
    let left_out: Vec<String> = std::fs::read_dir(dir.join("tests"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| {
            std::path::Path::new(file)
                .extension()
                .is_some_and(|e| e == "rs")
        })
        .filter(|file| {
            !here.contains(&format!("#[path = \"{file}\"]\n"))
                && !manifest.contains(&format!("path = \"tests/{file}\"\n"))
        })
        .collect();
    assert_eq!(
        left_out, [""; 0],
        "add them to tests/ui.rs or as a [[test]] to Cargo.toml"
    );
}
