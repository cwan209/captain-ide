//! A card that comes while the app is closed: the daemon runs the app's program as
//! `captain-desktop --notify <ask>…` (`captain-daemon/src/domains/absent.rs`). No window and no Dock
//! icon: it reads the cards, posts one notification, says which cards it told of, and ends.

use std::path::{Path, PathBuf};

use captain_client::Env;
use serde::Serialize;

use super::notes::{self, Note};
use crate::store::live;
use crate::ui::{language, saved};

/// Where the app writes down its own program for the daemon.
#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-app.json")
}

/// Set by the real app only: a test must not name its own program in a home.
#[derive(Debug, Clone)]
pub struct File(pub PathBuf);

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for File {}

impl File {
    pub fn write(&self) {
        #[derive(Serialize)]
        struct Saved {
            program: PathBuf,
        }
        if let Ok(program) = std::env::current_exe() {
            saved::write(&self.0, &Saved { program });
        }
    }
}

/// What to say of these cards, and the cards it covers. Not covered: those the app does not show
/// (yet), such as a plan that is still being checked.
///
/// # Errors
/// The daemon could not be asked.
pub fn read(env: &Env, asks: &[String]) -> Result<Option<(Note, Vec<String>)>, String> {
    language::apply(language::load(&language::path(&env.captain_home())));
    let data = live::once(env).map_err(|e| e.body.message)?;
    Ok(notes::waiting(&data, asks))
}

/// Posts it. `end` learns whether it is out: macOS throws one away without a word when the person did
/// not allow Captain any. On macOS this ends the process.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn post(env: Env, note: Note, end: impl FnOnce(Result<(), String>) + 'static) {
    use std::time::Duration;

    use gpui_kit::{SystemNotification, WindowingRequest};

    use super::permission;
    use crate::ui::launch;

    /// macOS takes the notification from a process that is still there; a click in that time comes
    /// to this process too.
    const STAYS: Duration = Duration::from_secs(5);
    /// The first time ever macOS asks the person. Less than the daemon waits.
    const ANSWERED_WITHIN: Duration = Duration::from_secs(45);

    if cfg!(target_os = "macos") && !is_bundled() {
        // Not one of its own: macOS shows this as Script Editor's, and a click does not lead here.
        let job = launch::Job::Notification(note.title, note.body);
        end(launch::real().run(&job));
        return;
    }
    let app = gpui_kit::application().with_windowing(WindowingRequest::Headless);
    // The person opens the app meanwhile: macOS brings this process forward instead.
    let home = env.clone();
    app.on_reopen(move |cx| open_app(&home, cx));
    app.run(move |cx| {
        cx.on_system_notification_response(move |_, cx| open_app(&env, cx));
        let answer = permission::ask();
        cx.spawn(async move |cx| {
            let allowed = cx
                .background_executor()
                .spawn(async move { answer.recv_timeout(ANSWERED_WITHIN) })
                .await;
            if allowed != Ok(true) {
                end(Err("macOS does not let Captain notify".to_owned()));
                cx.update(|cx| cx.quit());
                return;
            }
            cx.update(|cx| {
                cx.show_system_notification(SystemNotification {
                    tag: note.tag.into(),
                    title: note.title.into(),
                    body: note.body.into(),
                    actions: Vec::new(),
                });
            });
            end(Ok(()));
            cx.background_executor().timer(STAYS).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn open_app(env: &Env, cx: &gpui_kit::App) {
    let _ = crate::store::start::reopen_after_quit(env);
    cx.quit();
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[must_use]
pub fn is_bundled() -> bool {
    std::env::current_exe().is_ok_and(|exe| crate::store::start::own_bundle(&exe).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_written_where_the_daemon_looks() {
        let d = tempfile::tempdir().unwrap();
        File(path(d.path())).write();
        let raw = std::fs::read_to_string(d.path().join("desktop-app.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(Path::new(v["program"].as_str().unwrap()).is_file(), "{raw}");
    }
}
