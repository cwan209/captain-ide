//! The title bar's connection line. The store keeps the daemon's own words (`Data::error`) for the
//! tooltip; the bar says what it means in a few words, without socket paths (dogfood #604:
//! `未连接：captaind is not running (ENOENT at …/captaind.sock)`).

use crate::t;
/// How the store's own start messages begin in Chinese (`store/live.rs`, `store/start.rs`):
/// matched in either language, because the language may change while one is shown.
const STARTING: &str = "正在启动"; // lang: as-is
const CANNOT: &str = "无法"; // lang: as-is

/// What the bar shows while offline, and the detail behind it (for the tooltip), if any.
#[must_use]
pub fn offline(error: Option<&str>) -> (String, Option<String>) {
    let Some(e) = error else {
        return (
            t!(
                "正在连接 Captain 后台…",
                "Connecting to the Captain daemon…"
            )
            .to_owned(),
            None,
        );
    };
    let short = if e.starts_with(STARTING) || e.starts_with("Starting captaind") {
        return (e.to_owned(), None);
    } else if e.starts_with("capi daemon") || e.starts_with(CANNOT) || e.starts_with("Cannot") {
        t!(
            "未连接：Captain 后台启动失败",
            "Offline: the Captain daemon failed to start"
        )
    } else if e.contains("daemon is starting") {
        // It resumes one agent after the other, which takes seconds for each.
        return (
            t!(
                "Captain 后台正在启动，在接回 agent…",
                "The Captain daemon is starting and resuming agents…"
            )
            .to_owned(),
            None,
        );
    } else if e.contains(" is too large to send") {
        t!(
            "任务数据太大，读不出来",
            "The task data is too large to load"
        )
    } else if e.contains("not running") {
        t!(
            "未连接：Captain 后台没在运行",
            "Offline: the Captain daemon is not running"
        )
    } else if e.contains("protocol")
        || e.contains("version")
        // An answer the snapshot does not allow: "invalid task.tree result: …".
        || (e.starts_with("invalid ") && e.contains(" result: "))
    {
        t!(
            "未连接：后台版本不一致，请更新 Captain",
            "Offline: daemon version mismatch, update Captain"
        )
    } else if e.contains("permission") || e.contains("EACCES") {
        t!(
            "未连接：没有权限连 Captain 后台",
            "Offline: no permission to reach the Captain daemon"
        )
    } else {
        t!(
            "未连接：和 Captain 后台的连接断了",
            "Offline: lost the connection to the Captain daemon"
        )
    };
    (short.to_owned(), Some(e.to_owned()))
}

/// A daemon that is there but answers nothing (`store::silence`).
#[must_use]
pub fn silent() -> (String, Option<String>) {
    (
        t!(
            "Captain 后台没有回应",
            "The Captain daemon is not answering"
        )
        .to_owned(),
        Some(
            t!(
                "你刚才做的还没有得到答复。它恢复后会接着处理，先不要重复点。",
                "What you did last has no answer yet. It goes through once the daemon answers again, so do not repeat it."
            )
            .to_owned(),
        ),
    )
}

/// After an upgrade replaced Captain.app while it ran, this process still runs the old app against
/// the new daemon (Luke's Mac mini 12/21: two old windows kept the old UI). `app` is this build
/// (`dev` for a build without a hash: never flagged), `daemon` the connected daemon's.
#[must_use]
pub fn outdated(app: &str, daemon: Option<&str>) -> Option<&'static str> {
    let daemon = daemon.filter(|d| !d.is_empty())?;
    (app != "dev" && daemon != app).then(|| {
        t!(
            "Captain 已更新：点这里重新打开",
            "Captain was updated: click to reopen"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_older_than_its_daemon_asks_to_reopen() {
        assert!(outdated("aaa", Some("bbb")).is_some());
        assert_eq!(outdated("aaa", Some("aaa")), None);
        assert_eq!(outdated("dev", Some("bbb")), None);
        assert_eq!(outdated("aaa", None), None);
        assert_eq!(outdated("aaa", Some("")), None);
    }

    #[test]
    fn says_what_it_means_without_paths() {
        assert_eq!(offline(None).0, "正在连接 Captain 后台…");
        let (s, d) = offline(Some(
            "captaind is not running (ENOENT at /Users/x/.captain/captaind.sock)",
        ));
        assert_eq!(s, "未连接：Captain 后台没在运行");
        assert!(d.is_some_and(|d| d.contains("ENOENT")));
        assert_eq!(
            offline(Some("正在启动 Captain 后台…")).0,
            "正在启动 Captain 后台…"
        );
        assert_eq!(
            offline(Some(
                "capi daemon start 失败：Bootstrap failed（captaind is not running …）"
            ))
            .0,
            "未连接：Captain 后台启动失败"
        );
        assert_eq!(
            offline(Some("captaind closed the connection")).0,
            "未连接：和 Captain 后台的连接断了"
        );
        let (s, d) = offline(Some(
            "the answer to task.tree is too large to send: frame of 17000000 bytes exceeds 16777216",
        ));
        assert_eq!(s, "任务数据太大，读不出来");
        assert!(d.is_some_and(|d| d.contains("task.tree")));
        assert_eq!(
            offline(Some(
                "invalid task.tree result: nodes.0.task: \"id\" is a required property"
            ))
            .0,
            "未连接：后台版本不一致，请更新 Captain"
        );
        assert_eq!(
            offline(Some("daemon is starting")).0,
            "Captain 后台正在启动，在接回 agent…"
        );
        assert!(!offline(Some("anything at /Users/x/y")).0.contains("/Users"));
    }
}
