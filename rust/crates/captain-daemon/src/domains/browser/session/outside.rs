//! Links that open another program (`vscode:`, `slack:`, `mailto:`). Chrome asks about them in a
//! window of its own that no command can answer, and until then the tab takes no click or key, not
//! even after a reload. A script in every page hears of the link first: without a window it stops
//! it there, with one the person answers.

use serde_json::{Value, json};

use super::super::cdp::{Cdp, CdpEvent};
use super::{Session, err};
use captain_protocol::{CaptainError, ErrorCode};

const NAME: &str = "captainOutside";
/// A world of its own: the page sees neither the script nor its name.
const WORLD: &str = "captain";

const WATCH: &str = r"globalThis.navigation?.addEventListener('navigate',(e)=>{
  const scheme=/^[a-z][a-z0-9+.-]*:/i.exec(e.destination.url)?.[0].toLowerCase()??'';
  if(['','http:','https:','about:','blob:','data:','file:','javascript:','chrome:','chrome-error:'].includes(scheme)) return;
  if(STOP&&e.cancelable) e.preventDefault();
  globalThis.captainOutside?.(scheme);
});";

pub(super) fn watch(cdp: &Cdp, headed: bool, s: Option<&str>) {
    let binding = json!({ "name": NAME, "executionContextName": WORLD });
    cdp.send("Runtime.addBinding", binding, s);
    let source = WATCH.replace("STOP", if headed { "false" } else { "true" });
    cdp.send(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": source, "worldName": WORLD }),
        s,
    );
}

impl Session {
    pub(super) fn on_outside(&self, ev: &CdpEvent) {
        let of = |key: &str| ev.params.get(key).and_then(Value::as_str);
        let (Some(NAME), Some(scheme), Some(session)) =
            (of("name"), of("payload"), ev.session.as_deref())
        else {
            return;
        };
        let text = if self.headed {
            format!("a link opens another program ({scheme}): Chrome's window asks about it")
        } else {
            format!("a link to another program ({scheme}) was not followed")
        };
        if let Some(t) = self.lock().tabs.values_mut().find(|t| t.session == session) {
            t.outside = Some(scheme.to_owned());
        }
        self.note_console(session, "warning".into(), text);
    }

    pub(super) fn forget_outside(&self, id: &str) {
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.outside = None;
        }
    }

    /// An error when the click that just ended was on such a link.
    pub(super) fn went_outside(&self, id: &str, r: &str) -> Result<(), CaptainError> {
        let scheme = self.lock().tabs.get_mut(id).and_then(|t| t.outside.take());
        let Some(scheme) = scheme else { return Ok(()) };
        let e = err(
            ErrorCode::Conflict,
            format!("{r} opens another program ({scheme})"),
        );
        Err(if self.headed {
            e.with_hint("Chrome asks the person in its window; until then the tab takes no input")
        } else {
            e.with_hint("the shared browser does not start programs; the page is as it was")
        })
    }
}
