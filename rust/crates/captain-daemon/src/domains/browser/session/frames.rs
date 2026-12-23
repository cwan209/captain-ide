//! The page's accessibility tree with its frames. Chrome answers per frame; a frame from another
//! site runs in its own process and is left out (the snapshot says so).

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::{Session, snapshot};

/// Ids of the frames inside `tree`, outer ones first.
fn inner_frames(tree: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut open = vec![tree];
    while let Some(t) = open.pop() {
        for c in t
            .get("childFrames")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.extend(
                c.pointer("/frame/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
            open.push(c);
        }
    }
    out
}

impl Session {
    async fn frame_nodes(&self, session: &str, params: Value) -> Result<Vec<Value>, CaptainError> {
        let mut r = self
            .cdp
            .call("Accessibility.getFullAXTree", params, Some(session))
            .await?;
        Ok(match r.get_mut("nodes").map(Value::take) {
            Some(Value::Array(nodes)) => nodes,
            _ => Vec::new(),
        })
    }

    pub(super) async fn ax_nodes(&self, session: &str) -> Result<Vec<Value>, CaptainError> {
        let mut nodes = self.frame_nodes(session, json!({})).await?;
        let tree = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(session))
            .await?;
        for frame in inner_frames(tree.get("frameTree").unwrap_or(&Value::Null)) {
            // A frame can go, or belong to another process, while we ask.
            let id = json!({ "frameId": frame });
            let Ok(owner) = self
                .cdp
                .call("DOM.getFrameOwner", id.clone(), Some(session))
                .await
            else {
                continue;
            };
            let Some(owner) = owner.get("backendNodeId").and_then(Value::as_i64) else {
                continue;
            };
            if let Ok(inner) = self.frame_nodes(session, id).await {
                snapshot::graft(&mut nodes, owner, &frame, inner);
            }
        }
        Ok(nodes)
    }
}
