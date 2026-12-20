//! The title bar's connection line. The store keeps the daemon's own words (`Data::error`) for the
//! tooltip; the bar says what it means in a few Chinese words, without socket paths (dogfood #604:
//! `未连接：captaind is not running (ENOENT at …/captaind.sock)`).

/// What the bar shows while offline, and the detail behind it (for the tooltip), if any.
#[must_use]
pub fn offline(error: Option<&str>) -> (String, Option<String>) {
    let Some(e) = error else {
        return ("正在连接 captaind…".to_owned(), None);
    };
    let short = if e.starts_with("正在启动") {
        return (e.to_owned(), None);
    } else if e.starts_with("capi daemon") || e.starts_with("无法") {
        "未连接：captaind 启动失败"
    } else if e.contains("not running") {
        "未连接：captaind 没在运行"
    } else if e.contains("protocol") || e.contains("version") {
        "未连接：captaind 版本不一致，请更新 Captain"
    } else if e.contains("permission") || e.contains("EACCES") {
        "未连接：没有权限连 captaind"
    } else {
        "未连接：和 captaind 的连接断了"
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
