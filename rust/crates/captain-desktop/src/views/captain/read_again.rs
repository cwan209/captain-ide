//! A read of the conversation that failed is tried again. It waited for Captain's next news
//! instead: an app opened before the daemon answered said "No conversation yet" over a long
//! conversation until then (seen once in six starts, Mac mini 12/22).

use std::time::Duration;

use gpui_kit::Context;

use super::view::CaptainPanel;

const WAIT: Duration = Duration::from_secs(2);

/// Reads the conversation once more in a moment, unless news has brought a newer read.
pub(super) fn read_chat_again(at: u64, cx: &mut Context<CaptainPanel>) {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(WAIT).await;
        let _ = this.update(cx, |this, cx| {
            if this.chat_at == Some(at) {
                this.chat_at = None;
                this.sync_chat(cx);
            }
        });
    })
    .detach();
}
