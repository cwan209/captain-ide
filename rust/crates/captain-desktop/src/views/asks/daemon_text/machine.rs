//! What holds up every agent at once: a full disk, the account's usage limit.

use super::{Next, Said, between, some};
use crate::{t, tf};

const DISK_LOW: &str = "The disk with Captain's data is almost full ";
const FREE: &str = " MB free)";
const UNTIL: &str = " Captain starts no new agent until ";
const DISK_WAS_FULL: &str = "The disk with Captain's data ran full";
const ROOM: &str = " There is room again (";
const LIMIT: &str = "The usage limit is reached";
const SAYS: &str = "\nThe agent says: ";

pub(super) fn machine(b: &str) -> Option<Said> {
    if let Some(rest) = b.strip_prefix(DISK_LOW) {
        let free = between(rest, "(", FREE)?;
        let needed = between(rest, UNTIL, " MB")?;
        return some(
            t!("磁盘快满了", "Disk almost full"),
            tf!(
                "Captain 存数据的磁盘只剩 {free} MB。先不启动新的 agent，免得做到一半存不下。\n清理一下磁盘；空出 {needed} MB 以后，Captain 会自己接着做。",
                "The disk that holds Captain's data has only {free} MB left. No new agent starts, so that no work is lost halfway.\nFree some space. Once {needed} MB are free, Captain goes on by itself."
            ),
            Next::Read,
        );
    }
    if b.starts_with(DISK_WAS_FULL) {
        let free = between(b, ROOM, FREE)?;
        return some(
            t!("磁盘满过", "Disk ran full"),
            tf!(
                "Captain 存数据的磁盘写满过，那段时间的进展没能记下来。现在有空间了（剩 {free} MB），Captain 已经重启，重新看过每个任务，正在接着做。\n你不用处理，但磁盘再写满还会这样。",
                "The disk that holds Captain's data ran full, and what happened meanwhile could not be recorded. There is room again ({free} MB free): Captain restarted, looked at every task again and goes on.\nNothing for you to do, but it happens again if the disk fills up."
            ),
            Next::Read,
        );
    }
    if b.starts_with(LIMIT) {
        // When it resets stands in the agent's own words.
        let says = b.split_once(SAYS).map_or("", |(_, s)| s.trim());
        return some(
            t!("用量到上限了", "Usage limit reached"),
            tf!(
                "账号的用量到上限了，先不启动新的 agent。Captain 会自己再试，恢复后每个 agent 从停下的地方接着做。\n点「继续启动」现在就试一次。\n{says}",
                "The account's usage limit is reached, so no new agent starts. Captain tries again by itself, and then every agent goes on from where it stopped.\nClick “Go on” to try right now.\n{says}"
            ),
            Next::GoOn,
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{ask, daemon_writes, reads_well};
    use super::*;

    #[test]
    fn the_cards_read_well() {
        let card = |body| ask("stuck", None, body);
        reads_well(vec![
            (
                card(
                    "The disk with Captain's data is almost full (120 MB free). Captain starts no new agent until 500 MB are free; then it goes on by itself.\nFree some space.",
                ),
                "120 MB",
                Next::Read,
            ),
            (
                card(
                    "The disk with Captain's data ran full, and Captain could not record what happened in that time. There is room again (900 MB free): Captain restarted itself, looked at every task anew and goes on by itself.\nNothing to do now, but it happens again if the disk fills up. Close this card when you have read it.",
                ),
                "900 MB",
                Next::Read,
            ),
            (
                card(
                    "The usage limit is reached. Captain starts no new agent. It tries again by itself, and once that works every agent goes on from where it stopped. Close this card to try right now.\nThe agent says: You've hit your session limit · resets 3pm",
                ),
                "resets 3pm",
                Next::GoOn,
            ),
        ]);
    }

    #[test]
    fn the_daemon_still_writes_the_markers() {
        daemon_writes(&[
            ("disk.rs", &[DISK_LOW, FREE, UNTIL, DISK_WAS_FULL, ROOM]),
            ("runs/service/limit.rs", &[LIMIT, "\\nThe agent says: "]),
        ]);
    }
}
