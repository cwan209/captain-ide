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
            t!("正在连接 captaind…", "Connecting to captaind…").to_owned(),
            None,
        );
    };
    let short = if e.starts_with(STARTING) || e.starts_with("Starting captaind") {
        return (e.to_owned(), None);
    } else if e.starts_with("capi daemon") || e.starts_with(CANNOT) || e.starts_with("Cannot") {
        t!(
            "未连接：captaind 启动失败",
            "Offline: captaind failed to start"
        )
    } else if e.contains("not running") {
        t!(
            "未连接：captaind 没在运行",
            "Offline: captaind is not running"
        )
    } else if e.contains("protocol") || e.contains("version") {
        t!(
            "未连接：captaind 版本不一致，请更新 Captain",
            "Offline: captaind version mismatch, update Captain"
        )
    } else if e.contains("permission") || e.contains("EACCES") {
        t!(
            "未连接：没有权限连 captaind",
            "Offline: no permission to reach captaind"
        )
    } else {
        t!(
            "未连接：和 captaind 的连接断了",
            "Offline: lost the connection to captaind"
        )
    };
    (short.to_owned(), Some(e.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_it_means_without_paths() {
        assert_eq!(offline(None).0, "正在连接 captaind…");
        let (s, d) = offline(Some(
            "captaind is not running (ENOENT at /Users/x/.captain/captaind.sock)",
        ));
        assert_eq!(s, "未连接：captaind 没在运行");
        assert!(d.is_some_and(|d| d.contains("ENOENT")));
        assert_eq!(offline(Some("正在启动 captaind…")).0, "正在启动 captaind…");
        assert_eq!(
            offline(Some(
                "capi daemon start 失败：Bootstrap failed（captaind is not running …）"
            ))
            .0,
            "未连接：captaind 启动失败"
        );
        assert_eq!(
            offline(Some("captaind closed the connection")).0,
            "未连接：和 captaind 的连接断了"
        );
        assert!(!offline(Some("anything at /Users/x/y")).0.contains("/Users"));
    }
}
