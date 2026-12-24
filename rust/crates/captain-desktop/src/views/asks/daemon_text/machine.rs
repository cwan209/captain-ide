//! What holds up every agent at once: a full disk, the account's usage limit.

use super::{Next, Said, between, some};
use crate::{t, tf};

const DISK_LOW: &str = "The disk with Quoll's data is almost full ";
const FREE: &str = " MB free)";
const UNTIL: &str = " Quoll starts no new agent until ";
const DISK_WAS_FULL: &str = "The disk with Quoll's data ran full";
const DISK_FAILED: &str = "The disk with Quoll's data failed for a moment";
const ROOM: &str = " There is room again (";
const LIMIT: &str = "The usage limit is reached";
const UNCHECKED: &str = "Claude Code refuses what agents want to run";
const SAYS: &str = "\nThe agent says: ";

const NO_BACKUP: &str = "Quoll can no longer back up its database: ";
const NEWEST: &str = "The newest good backup is from ";
const COPY: &str = "3. copy \"";
const COPY_TO: &str = "\" to \"";
const COPY_END: &str = "\"; 4. ";

const FILE_GONE: &str = "Quoll's database file was moved or deleted while Quoll runs: ";
const SAVED: &str = "everything so far is saved in \"";

const PORT_TAKEN: &str = "Quoll could not open its local web port ";
const PORT_WHY: &str = "). Until it can";

const ORPHANS: &str = "Quoll found files no task or run accounts for";
const NOT_DELETED: &str = "Nothing was deleted. ";
const UNCOMMITTED: &str = " (uncommitted files: ";

fn orphans(rest: &str) -> Option<Said> {
    let (n, rest) = rest.strip_prefix(" (")?.split_once("):\n")?;
    let list: Vec<String> = rest
        .split_once(NOT_DELETED)?
        .0
        .trim_end()
        .lines()
        .map(|l| match l.split_once(UNCOMMITTED) {
            Some((p, n)) => {
                let n = n.trim_end_matches(')');
                tf!(
                    "{p}（有 {n} 个没提交的文件）",
                    "{p} ({n} uncommitted files)"
                )
            }
            None => l.to_owned(),
        })
        .collect();
    let list = list.join("\n");
    some(
        t!("多出来的文件夹", "Folders of no task"),
        tf!(
            "Quoll 的文件夹里有 {n} 个文件夹不属于任何任务，多半是恢复过旧备份，或中途断电留下的。什么都没有删：\n{list}\n\n先看看里面有没有要留的，不要的文件夹可以直接删掉。提交过的内容都在分支里，没提交的文件只在文件夹里。",
            "{n} folders in Quoll's folder belong to no task, probably since an older backup was put back or the power failed. Nothing was deleted:\n{list}\n\nLook whether you want to keep anything, and delete the other folders. What was committed is on its branch; uncommitted files are only in the folder."
        ),
        Next::Read,
    )
}

/// The port the connectors go through (`web/listen.rs`).
fn port_taken(rest: &str) -> Option<Said> {
    let (port, why) = rest.split_once(PORT_WHY)?.0.split_once(" (")?;
    let find = format!("`lsof -nP -iTCP:{port} -sTCP:LISTEN`");
    some(
        t!("连接器的端口打不开", "Connector port not open"),
        tf!(
            "Quoll 打不开本机的端口 {port}：{why}。agent 照常启动，但用不了连接器。\n多半是别的程序占着它，在终端里运行这行就能看到是谁：\n{find}\n退出那个程序，Quoll 几秒内就会接上，这张卡片会自己关掉。在那之前启动的 agent 要重启才有连接器。",
            "Quoll cannot open port {port} on this Mac: {why}. Agents still start, but without connectors.\nUsually another program holds it. This line in a terminal names it:\n{find}\nQuit that program: Quoll takes the port within seconds and this card closes by itself. Agents started before that need a restart to get their connectors."
        ),
        Next::Read,
    )
}

/// `2026-12-22T03:00:00.000Z` for a person.
fn at(iso: &str) -> String {
    format!("{} UTC", iso.get(..16).unwrap_or(iso).replace('T', " "))
}

fn no_backup(rest: &str) -> Option<Said> {
    let title = t!("备份不了数据库", "No database backup");
    let newest = between(rest, NEWEST, "Z").map(at);
    let steps = rest.split_once(COPY).and_then(|(_, c)| {
        let (from, c) = c.split_once(COPY_TO)?;
        Some((from, c.split_once(COPY_END)?.0))
    });
    let text = if let (Some(newest), Some((from, db))) = (&newest, steps) {
        tf!(
            "Quoll 的数据库文件坏了一部分，没法再备份了。最后一份好的备份是 {newest} 的，之后的进展不在里面。\n想回到那份备份：\n1. 退出 Quoll，并停掉它的后台\n2. 把 {db} 和同名的 -wal、-shm 文件一起移到一个新文件夹，不要删\n3. 把 {from} 复制成 {db}，再打开 Quoll",
            "Quoll's database file is damaged in part, so it can no longer be backed up. The last good backup is from {newest}; what came after is not in it.\nTo go back to that backup:\n1. Quit Quoll and stop its background service\n2. Move {db} and the -wal and -shm files of the same name together into a new folder; delete none\n3. Copy {from} to {db}, then open Quoll"
        )
    } else {
        let why = rest.split_once(". The").map_or(rest, |(w, _)| w);
        let last = newest.map_or_else(
            || t!("还没有任何备份。", "There is no backup yet.").to_owned(),
            |n| {
                tf!(
                    "最后一份好的备份是 {n} 的。",
                    "The last good backup is from {n}."
                )
            },
        );
        tf!(
            "Quoll 每天备份一次数据库，现在一直失败：{why}。{last}",
            "Quoll backs up its database every day, and that keeps failing: {why}. {last}"
        )
    };
    some(title, text, Next::Read)
}

fn file_gone(rest: &str) -> Option<Said> {
    let saved = match between(rest, SAVED, "\"") {
        Some(copy) => tf!(
            "到现在为止的内容已经存了一份：{copy}",
            "Everything so far is saved in {copy}"
        ),
        None => t!(
            "想存一份副本，但没存成。",
            "Saving a copy was tried and failed."
        )
        .to_owned(),
    };
    some(
        t!("数据库文件不见了", "Database file gone"),
        tf!(
            "Quoll 还在运行，它的数据库文件却被移走或删掉了。{saved}\n请尽快退出 Quoll、停掉它的后台，再重新打开。停下时它会再存一次；重新打开时，如果文件还是不在，它会告诉你怎么把最新的一份放回去。\n在那之前如果后台崩溃，这份副本之后的内容会丢。",
            "Quoll is still running, but its database file was moved or deleted. {saved}\nQuit Quoll and stop its background service soon, then open it again. It saves once more as it stops; if the file is still missing when it opens, it says how to put the newest copy back.\nIf the background service crashes before that, what came after this copy is lost."
        ),
        Next::Read,
    )
}

pub(super) fn machine(b: &str) -> Option<Said> {
    if let Some(rest) = b.strip_prefix(ORPHANS) {
        return orphans(rest);
    }
    if let Some(rest) = b.strip_prefix(FILE_GONE) {
        return file_gone(rest);
    }
    if let Some(rest) = b.strip_prefix(NO_BACKUP) {
        return no_backup(rest);
    }
    if let Some(rest) = b.strip_prefix(DISK_LOW) {
        let free = between(rest, "(", FREE)?;
        let needed = between(rest, UNTIL, " MB")?;
        return some(
            t!("磁盘快满了", "Disk almost full"),
            tf!(
                "Quoll 存数据的磁盘只剩 {free} MB。先不启动新的 agent，免得做到一半存不下。\n清理一下磁盘；空出 {needed} MB 以后，Quoll 会自己接着做。",
                "The disk that holds Quoll's data has only {free} MB left. No new agent starts, so that no work is lost halfway.\nFree some space. Once {needed} MB are free, Quoll goes on by itself."
            ),
            Next::Read,
        );
    }
    if b.starts_with(DISK_WAS_FULL) {
        let free = between(b, ROOM, FREE)?;
        return some(
            t!("磁盘满过", "Disk ran full"),
            tf!(
                "Quoll 存数据的磁盘写满过，那段时间的进展没能记下来。现在有空间了（剩 {free} MB），Quoll 已经重启，重新看过每个任务，正在接着做。\n你不用处理，但磁盘再写满还会这样。",
                "The disk that holds Quoll's data ran full, and what happened meanwhile could not be recorded. There is room again ({free} MB free): Quoll restarted, looked at every task again and goes on.\nNothing for you to do, but it happens again if the disk fills up."
            ),
            Next::Read,
        );
    }
    if let Some(rest) = b.strip_prefix(PORT_TAKEN) {
        return port_taken(rest);
    }
    if b.starts_with(DISK_FAILED) {
        return some(
            t!("磁盘出过错", "Disk failed briefly"),
            t!(
                "Quoll 存数据的磁盘有一会儿读写出错（不是写满），那段时间的进展没能记下来。Quoll 已经重启，重新看过每个任务，正在接着做。\n你现在不用处理。如果这张卡片又出现，请检查一下磁盘。",
                "The disk that holds Quoll's data failed to read or write for a moment (it is not full), and what happened meanwhile could not be recorded. Quoll restarted, looked at every task again and goes on.\nNothing for you to do now. If this card comes again, check the disk."
            )
            .to_owned(),
            Next::Read,
        );
    }
    if b.starts_with(LIMIT) {
        // When it resets stands in the agent's own words.
        let says = b.split_once(SAYS).map_or("", |(_, s)| s.trim());
        return some(
            t!("用量到上限了", "Usage limit reached"),
            tf!(
                "账号的用量到上限了，先不启动新的 agent。Quoll 会自己再试，恢复后每个 agent 从停下的地方接着做。\n点「继续启动」现在就试一次。\n{says}",
                "The account's usage limit is reached, so no new agent starts. Quoll tries again by itself, and then every agent goes on from where it stopped.\nClick “Go on” to try right now.\n{says}"
            ),
            Next::GoOn,
        );
    }
    if b.starts_with(UNCHECKED) {
        return some(
            t!("Claude 拒绝执行命令", "Claude refuses to run commands"),
            t!(
                "Claude Code 的 auto 模式要先做安全检查，但检查没有运行，所以 agent 的命令几乎都被拒绝，做不了事。常见原因：Claude 的请求走了公司网关（ANTHROPIC_BASE_URL），网关没有转发这项检查。\n想现在就继续：在 config.json 里把 agents.permissionMode 设成 acceptEdits，停掉正在跑的 agent，再重新开始任务。改了以后没有这项安全检查，worker 遇到没有规则的步骤会来问你。\n想保留 auto 模式：请管网关的人转发这项检查，说明在 https://code.claude.com/docs/en/auto-mode-classifier-billing",
                "Claude Code's auto mode checks for safety first, but that check does not run, so nearly every command is refused and agents cannot work. Usual cause: Claude's requests go through a company gateway (ANTHROPIC_BASE_URL) that does not pass the check on.\nTo go on now: set agents.permissionMode to acceptEdits in config.json, stop the running agents and start their tasks again. This safety check is then off, and a worker asks you about steps no rule covers.\nTo keep auto mode: ask whoever runs the gateway to pass the check on, see https://code.claude.com/docs/en/auto-mode-classifier-billing"
            )
            .to_owned(),
            Next::Read,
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
                    "Quoll could not open its local web port 4798 (Address already in use (os error 48)). Until it can, agents start without connectors, and the browser version and outside MCP clients cannot connect. Usually another program holds the port: `lsof -nP -iTCP:4798 -sTCP:LISTEN` names it. Quit it and Quoll takes the port within seconds; this card closes by itself.",
                ),
                "`lsof -nP -iTCP:4798 -sTCP:LISTEN`",
                Next::Read,
            ),
            (
                card(
                    "Quoll found files no task or run accounts for (2):\n- /h/runs/r_1\n- /h/worktrees/t_1 (uncommitted files: 3)\n\nNothing was deleted. Check them, then `capi orphans list` and `capi orphans remove --params '{\"paths\":[…]}' --yes` for the ones to go. Uncommitted files are put on a branch first.",
                ),
                "3",
                Next::Read,
            ),
            (
                card(
                    "The disk with Quoll's data is almost full (120 MB free). Quoll starts no new agent until 500 MB are free; then it goes on by itself.\nFree some space.",
                ),
                "120 MB",
                Next::Read,
            ),
            (
                card(
                    "The disk with Quoll's data ran full, and Quoll could not record what happened in that time. There is room again (900 MB free): Quoll restarted itself, looked at every task anew and goes on by itself.\nNothing to do now, but it happens again if the disk fills up. Close this card when you have read it.",
                ),
                "900 MB",
                Next::Read,
            ),
            (
                card(
                    "The disk with Quoll's data failed for a moment (it is not full), and Quoll could not record what happened in that time. Quoll restarted itself, looked at every task anew and goes on by itself.\nNothing to do now. If this card comes again, check the disk. Close this card when you have read it.",
                ),
                "Quoll",
                Next::Read,
            ),
            (
                card(
                    "The usage limit is reached. Quoll starts no new agent. It tries again by itself, and once that works every agent goes on from where it stopped. Close this card to try right now.\nThe agent says: You've hit your session limit · resets 3pm",
                ),
                "resets 3pm",
                Next::GoOn,
            ),
            (
                card(
                    "Claude Code refuses what agents want to run: the safety check of its auto mode does not reach them, so agents cannot work.\nTo go on now: set \"agents\"",
                ),
                "acceptEdits",
                Next::Read,
            ),
            (
                card(
                    "Quoll can no longer back up its database: the database is damaged. The newest good backup is from 2026-12-22T03:00:00.000Z. To restore the newest one (everything after 2026-12-22T03:00:00.000Z is lost): 1. quit the Quoll app (it would start the daemon again), then capi daemon stop; 2. move \"/h/captain.db\", \"/h/captain.db-wal\" and \"/h/captain.db-shm\" (those that exist) together into a new folder, leaving and deleting none of them; 3. copy \"/h/backups/captain-1.db\" to \"/h/captain.db\"; 4. capi daemon start",
                ),
                "/h/backups/captain-1.db",
                Next::Read,
            ),
            (
                card(
                    "Quoll can no longer back up its database: permission denied. The newest good backup is from 2026-12-22T03:00:00.000Z.",
                ),
                "2026-12-22 03:00 UTC",
                Next::Read,
            ),
            (
                card(
                    "Quoll's database file was moved or deleted while Quoll runs: everything so far is saved in \"/h/backups/captain-1.db\", and Quoll saves once more when it stops. Stop it and start it again soon: if \"/h/captain.db\" is still missing then, it says how to put the newest copy back. A crash before that loses what came after this copy.",
                ),
                "/h/backups/captain-1.db",
                Next::Read,
            ),
        ]);
    }

    #[test]
    fn the_daemon_still_writes_the_markers() {
        daemon_writes(&[
            (
                "disk.rs",
                &[DISK_LOW, FREE, UNTIL, DISK_WAS_FULL, DISK_FAILED, ROOM],
            ),
            ("backup.rs", &[NO_BACKUP, NEWEST, FILE_GONE]),
            ("runs/service/limit.rs", &[LIMIT, "\\nThe agent says: "]),
            ("runs/service/unchecked.rs", &[UNCHECKED]),
            ("../web/listen.rs", &[PORT_TAKEN.trim_end(), PORT_WHY]),
            ("tasks/orphans.rs", &[ORPHANS, NOT_DELETED, UNCOMMITTED]),
        ]);
    }
}
