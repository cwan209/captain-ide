//! Choosing files for a page. The person's own clicks open the system's picker; an agent's must
//! not, since nobody answers it: Chrome then hands the choice over instead (`fileChooserOpened`).

use std::path::PathBuf;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::super::cdp::CdpEvent;
use super::{Session, err, guards};

/// How long a click may take to ask for files.
const ASKS_WITHIN: Duration = Duration::from_secs(3);

/// A page that asks for files: the field, and whether it takes several.
#[derive(Debug, Clone, Copy)]
pub(super) struct Chooser {
    field: i64,
    many: bool,
}

/// `done`: a file field that can be filled as it is. `null`: click it, it may ask for files.
const TAKES: &str = r"function(n){
  if(this.tagName!=='INPUT'||this.type!=='file') return null;
  if(this.matches(':disabled')) return 'is disabled';
  return n>1&&!this.multiple?'takes only one file':'done';
}";

/// The address of the field's own frame. A page can't fake `location`.
const FRAME: &str = "function(){ return location.href; }";

impl Session {
    pub(super) fn on_file_chooser(&self, ev: &CdpEvent) {
        let mut s = self.lock();
        let of = |sid: &str| ev.session.as_deref() == Some(sid);
        if let (Some(t), Some(field)) = (
            s.tabs.values_mut().find(|t| of(&t.session)),
            ev.params.get("backendNodeId").and_then(Value::as_i64),
        ) {
            let many = ev.params.get("mode").and_then(Value::as_str) == Some("selectMultiple");
            t.chooser = Some(Chooser { field, many });
        }
        drop(s);
        self.changed.notify_waiters();
    }

    /// While `on`, a page of this tab that asks for files opens no window for it.
    pub(super) fn catch_choosers(&self, id: &str, session: &str, on: bool) {
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.chooser = None;
        }
        let p = json!({ "enabled": on });
        self.cdp
            .send("Page.setInterceptFileChooserDialog", p, Some(session));
    }

    pub(super) fn chooser(&self, id: &str) -> Option<Chooser> {
        self.lock().tabs.get(id).and_then(|t| t.chooser)
    }

    /// Puts `files` into the file field `r`, or into the one that a click on `r` asks to fill. With
    /// `local`, only on a page of this machine, whatever it went to meanwhile.
    pub async fn upload(
        &self,
        id: &str,
        r: &str,
        files: &[PathBuf],
        local: bool,
    ) -> Result<(), CaptainError> {
        let (session, node) = self.backend_of(id, r)?;
        let n = json!([{ "value": files.len() }]);
        let field = if self.on_element(&session, node, r, TAKES, n).await? {
            node
        } else {
            self.catch_choosers(id, &session, true);
            let asked = match self.click_at(&session, node, r).await {
                Ok(()) => self.asked_for_files(id, r).await,
                Err(e) => Err(e),
            };
            self.catch_choosers(id, &session, false);
            let asked = asked?;
            if files.len() > 1 && !asked.many {
                return Err(err(ErrorCode::Conflict, format!("{r} takes only one file")));
            }
            asked.field
        };
        if local {
            let at = self
                .ask_element(&session, field, r, FRAME, json!([]))
                .await?;
            if !at.is_some_and(|url| guards::is_local(&url)) {
                return Err(err(
                    ErrorCode::Forbidden,
                    format!("{r} is no longer on a localhost page"),
                ));
            }
        }
        self.cdp
            .call(
                "DOM.setFileInputFiles",
                json!({ "files": files, "backendNodeId": field }),
                Some(&session),
            )
            .await?;
        self.settle(&session, Duration::from_millis(300)).await;
        Ok(())
    }

    async fn asked_for_files(&self, id: &str, r: &str) -> Result<Chooser, CaptainError> {
        let asked = async {
            loop {
                let changed = self.changed.notified();
                if let Some(c) = self.chooser(id) {
                    return c;
                }
                changed.await;
            }
        };
        tokio::time::timeout(ASKS_WITHIN, asked).await.map_err(|_| {
            err(
                ErrorCode::Conflict,
                format!("{r} was clicked and did not ask for files"),
            )
            .with_hint("name the file field or the button that opens the file picker")
        })
    }
}
