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
    /// to this process too. Longer than a banner is on screen (about 5 s), so that a click on it
    /// does not meet a process that is just ending.
    const STAYS: Duration = Duration::from_secs(8);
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
    let opening = Opening::default();
    let (home, reopened) = (env.clone(), opening.clone());
    app.on_reopen(move |cx| reopened.open_app(&home, cx));
    app.run(move |cx| {
        let clicked = opening.clone();
        cx.on_system_notification_response(move |_, cx| clicked.open_app(&env, cx));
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
            if !opening.has_begun() {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

/// A click opens the app once, though macOS tells of it twice: it hands over the click and then brings
/// this process to the front. A process that is gone by then gets the person the alert "The
/// application Captain is not open anymore" (seen 12/24), so this one ends a little later.
#[cfg(any(target_os = "macos", captain_desktop_linux, test))]
#[derive(Debug, Clone, Default)]
struct Opening(std::rc::Rc<std::cell::Cell<bool>>);

#[cfg(any(target_os = "macos", captain_desktop_linux, test))]
impl Opening {
    /// True for the first caller only.
    fn begin(&self) -> bool {
        !self.0.replace(true)
    }

    fn has_begun(&self) -> bool {
        self.0.get()
    }

    #[cfg(any(target_os = "macos", captain_desktop_linux))]
    fn open_app(&self, env: &Env, cx: &gpui_kit::App) {
        /// macOS needed 40 ms to come back to this process.
        const LINGERS: std::time::Duration = std::time::Duration::from_secs(1);

        if !self.begin() {
            return;
        }
        // It waits for this process to end.
        let _ = crate::store::start::reopen_after_quit(env);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(LINGERS).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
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
    fn a_click_that_macos_tells_of_twice_opens_the_app_once() {
        let click = Opening::default();
        let reopen = click.clone();
        assert!(!reopen.has_begun());
        assert!(click.begin());
        assert!(!reopen.begin());
        assert!(
            reopen.has_begun(),
            "the end of its stay must not cut the click short"
        );
    }

    #[test]
    fn the_program_is_written_where_the_daemon_looks() {
        let d = tempfile::tempdir().unwrap();
        File(path(d.path())).write();
        let raw = std::fs::read_to_string(d.path().join("desktop-app.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(Path::new(v["program"].as_str().unwrap()).is_file(), "{raw}");
    }
}
