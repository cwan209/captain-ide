//! Drawing helpers: the selected node's detail, its meta line, the action menu and a tree row.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::super::{Cx, dim};
use super::Menu;
use super::helpers::{
    cost_line, is_plan_check, is_plan_checking, is_verifying, live, usd, verdict_text,
};
use crate::panel::model::{Data, Node, icon_of};
use crate::panel::sidebar::fit;
use crate::panel::task::askview::voided;

/// The node, whole: title (never cut here), meta, schedule, dependencies, evidence, run, cost,
/// brief and acceptance.
pub(super) fn detail_lines(d: &Data, n: &Node) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let head = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let mut out = vec![Line::styled(format!("{} {}", icon_of(d, n), n.title), bold)];
    let meta = meta_of(d, n);
    if !meta.is_empty() {
        out.push(Line::styled(meta, dim()));
    }
    if n.parent_id.is_some()
        && let Some(w) = n.wave
    {
        let crit = if n.on_critical_path { " · 关键" } else { "" };
        out.push(Line::styled(
            format!("批次 {}{crit}", w + 1),
            if n.on_critical_path {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                dim()
            },
        ));
    }
    let title_of = |id: &str| d.node(id).map_or("?".to_owned(), |x| x.title.clone());
    let waits: Vec<String> = d
        .deps
        .iter()
        .filter(|x| x.blocked_id == n.id)
        .map(|x| title_of(&x.blocker_id))
        .collect();
    let holds: Vec<String> = d
        .deps
        .iter()
        .filter(|x| x.blocker_id == n.id)
        .map(|x| title_of(&x.blocked_id))
        .collect();
    if !waits.is_empty() {
        out.push(Line::styled(format!("⇠ 等 {}", waits.join("、")), dim()));
    }
    if !holds.is_empty() {
        out.push(Line::styled(
            format!("⇢ {} 在等它", holds.join("、")),
            dim(),
        ));
    }
    // 证据: while a check runs the old verdict is hidden, so it is never read as the new one.
    let accent = Style::default().fg(Color::Yellow);
    if is_verifying(d, n) {
        out.push(Line::styled("证据 🔍 检查中…（verifier 在验收）", accent));
    } else if is_plan_checking(d, n) {
        out.push(Line::styled(
            "🔍 计划检查中：意见会作为评论出现在各节点上",
            accent,
        ));
    } else if let Some(v) = verdict_of(d, n) {
        let bad = n.verdict.as_ref().is_some_and(|x| x.result != "pass") || voided(d, &n.id);
        out.push(Line::from(vec![
            Span::styled(
                format!("证据 {v}"),
                // A failed check is shown, not asked: its Needs-you card is the red one.
                Style::default().fg(if bad { Color::Yellow } else { Color::Green }),
            ),
            Span::styled("  t 重验", dim()),
        ]));
    }
    if let Some(r) = d.run_of(n) {
        let state = if live(r) {
            r.state.as_str()
        } else {
            "已结束"
        };
        // Taken over = keys go to its terminal from the pane below, not to Captain (#250).
        let in_term = if r.taken_over && live(r) {
            " · 你在它的终端里"
        } else {
            ""
        };
        out.push(Line::styled(
            format!("run {} · {} · {state}{in_term}", r.role, r.model),
            dim(),
        ));
    }
    if let Some(c) = cost_line(n) {
        out.push(Line::styled(c, dim()));
    }
    let options = d.children(&n.id).filter(|x| x.is_option).count();
    if n.phase == "draft" && options > 0 {
        out.push(Line::raw(""));
        out.push(Line::styled(format!("{options} 个拆法待选"), head));
        out.push(Line::raw("选中一个 🔀 方案，按 p 两次用它，其余方案归档。"));
    }
    if !n.brief.trim().is_empty() {
        out.push(Line::raw(""));
        out.push(Line::styled("brief", head));
        out.extend(n.brief.lines().map(|l| Line::raw(l.to_owned())));
    }
    if !n.acceptance.trim().is_empty() {
        out.push(Line::raw(""));
        out.push(Line::styled("完成条件", head));
        out.extend(n.acceptance.lines().map(|l| Line::raw(l.to_owned())));
    }
    out
}

/// `PASS 2/2 · 草稿 · worker · sonnet · high · 大小 M · 1/3 · $0.25 · 仓库 x`.
/// A verdict whose worktree changed under the check reads void, not PASS (#304).
fn verdict_of(d: &Data, n: &Node) -> Option<String> {
    if voided(d, &n.id) {
        return Some("验收作废（验收时工作区变了）".into());
    }
    verdict_text(n)
}

pub(super) fn meta_of(d: &Data, n: &Node) -> String {
    if n.is_option {
        return format!("方案 · {}", n.brief.lines().next().unwrap_or(""));
    }
    let mut parts: Vec<String> = Vec::new();
    if is_verifying(d, n) {
        parts.push("验证中…".into());
    } else if is_plan_checking(d, n) {
        parts.push("计划检查中…".into());
    } else if let Some(v) = verdict_of(d, n) {
        parts.push(v);
    }
    if n.phase == "draft" {
        parts.push("草稿".into());
    }
    // With a run, its own model stands in for the planned one.
    match d.run_of(n) {
        Some(r) => {
            parts.push(if is_plan_check(r) {
                "计划检查".into()
            } else {
                r.role.clone()
            });
            parts.push(r.model.clone());
        }
        None => parts.extend(n.model.clone()),
    }
    parts.extend(n.effort.clone());
    if let Some(s) = &n.size {
        parts.push(format!("大小 {s}"));
    }
    if n.badges.total > 0 {
        parts.push(format!("{}/{}", n.badges.done, n.badges.total));
    }
    if n.badges.cost_usd > 0.0 {
        parts.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    // Where a tree works, on its top-level task only: subtasks share it.
    if n.parent_id.is_none() {
        if n.no_repo {
            parts.push("无仓库".into());
        } else if let Some(r) = &n.repo {
            parts.push(format!("仓库 {}", r.rsplit('/').next().unwrap_or(r)));
        }
    }
    parts.join(" · ")
}

pub(super) fn draw_menu(f: &mut Frame<'_>, menu: &mut Menu, within: Rect, at: u16) {
    let label_w = menu
        .items
        .iter()
        .map(|a| a.label().width() + 6)
        .max()
        .unwrap_or(8);
    let cell = label_w + 4;
    // Rows: a dim group name before each group when the page has room for them; else the bare
    // items, in two columns if need be, rather than losing the last ones (删除 among them): the
    // page sits above the agent's terminal and can be short.
    let columns = menu_columns(menu, within.height as usize);
    let cols = columns.len().max(1);
    let rows = columns.iter().map(Vec::len).max().unwrap_or(0);
    let width = u16::try_from(cell * cols + 2)
        .unwrap_or(within.width)
        .min(within.width.saturating_sub(2));
    let height = u16::try_from(rows + 2)
        .unwrap_or(within.height)
        .min(within.height);
    let top = at.min(within.bottom().saturating_sub(height)).max(within.y);
    let area = Rect::new(
        within.x + 2.min(within.width.saturating_sub(1)),
        top,
        width,
        height,
    );
    menu.hits.clear();
    let cell_w = u16::try_from(cell).unwrap_or(0);
    let mut lines: Vec<Vec<Span<'_>>> = vec![Vec::new(); rows];
    for (col, entries) in columns.iter().enumerate() {
        for (row, entry) in entries.iter().enumerate() {
            let Some(line) = lines.get_mut(row) else {
                continue;
            };
            let i = match *entry {
                Entry::Item(item) => item,
                Entry::Head(group) => {
                    let name = super::keys::GROUPS.get(group).copied().unwrap_or("");
                    let head = format!(" {name}");
                    let pad = " ".repeat(cell.saturating_sub(head.width()));
                    line.push(Span::styled(format!("{head}{pad}"), dim()));
                    continue;
                }
            };
            let Some(item) = menu.items.get(i).copied() else {
                continue;
            };
            menu.hits.push((
                Rect::new(
                    area.x + 1 + cell_w * u16::try_from(col).unwrap_or(0),
                    area.y + 1 + u16::try_from(row).unwrap_or(0),
                    cell_w,
                    1,
                ),
                i,
            ));
            let style = if item.eval() && menu.parent {
                let grey = Style::default().fg(Color::DarkGray);
                if i == menu.sel {
                    grey.add_modifier(Modifier::REVERSED)
                } else {
                    grey
                }
            } else if i == menu.sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            // The marker as well as reverse video: it reads on any terminal and in a screen dump.
            let mark = if i == menu.sel { '▸' } else { ' ' };
            let label = format!("{mark}{} {} ", item.emoji(), item.label());
            let pad = " ".repeat(label_w.saturating_sub(label.width()));
            line.push(Span::styled(label, style));
            line.push(Span::raw(pad));
            line.push(Span::styled(format!("{:<4}", item.key()), dim()));
        }
        // A short column is padded so the next one starts at its own cell.
        for line in lines.iter_mut().skip(entries.len()) {
            line.push(Span::raw(" ".repeat(cell)));
        }
    }
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
            .block(Block::default().borders(Borders::ALL).title(" 操作 ")),
        area,
    );
}

#[derive(Clone, Copy)]
enum Entry {
    Head(usize),
    Item(usize),
}

/// The menu's columns. Group names go above each group whenever they fit: in one column, else in
/// two split between groups; a page too short even for that gets the bare items in two columns,
/// rather than losing the last ones (删除 among them): it sits above the agent's terminal.
fn menu_columns(menu: &Menu, height: usize) -> Vec<Vec<Entry>> {
    let mut groups: Vec<Vec<Entry>> = Vec::new();
    for (i, a) in menu.items.iter().enumerate() {
        let new = i == 0 || menu.items.get(i - 1).is_none_or(|b| b.group() != a.group());
        if new {
            groups.push(vec![Entry::Head(a.group())]);
        }
        if let Some(g) = groups.last_mut() {
            g.push(Entry::Item(i));
        }
    }
    let room = height.saturating_sub(2);
    let one: Vec<Entry> = groups.concat();
    if one.len() <= room {
        return vec![one];
    }
    let best = (1..groups.len())
        .map(|k| (groups[..k].concat(), groups[k..].concat()))
        .min_by_key(|(a, b)| a.len().max(b.len()));
    if let Some((a, b)) = best
        && a.len().max(b.len()) <= room
    {
        return vec![a, b];
    }
    let bare: Vec<Entry> = (0..menu.items.len()).map(Entry::Item).collect();
    let rows = if bare.len() <= room {
        bare.len()
    } else {
        bare.len().div_ceil(2)
    };
    bare.chunks(rows.max(1)).map(<[Entry]>::to_vec).collect()
}

/// `▸ - 🔄 Title ……… 1/3`, cut to `w` cells with the count kept.
pub(super) fn node_line(
    cx: &Cx<'_>,
    n: &Node,
    depth: usize,
    sel: bool,
    folded: bool,
    w: u16,
) -> Line<'static> {
    let fold = if cx.data.children(&n.id).next().is_none() {
        " "
    } else if folded {
        "+"
    } else {
        "-"
    };
    let checking = (is_verifying(cx.data, n) || is_plan_checking(cx.data, n))
        && !cx.data.asks().any(|a| a.task_id.as_deref() == Some(&n.id));
    let icon = if checking {
        "🔍"
    } else {
        icon_of(cx.data, n)
    };
    let lead = format!(
        "{}{}{fold}{icon} ",
        if sel { "▸" } else { " " },
        "  ".repeat(depth),
    );
    let right = if n.badges.total > 0 {
        format!(" {}/{}", n.badges.done, n.badges.total)
    } else {
        String::new()
    };
    let room = (w as usize).saturating_sub(lead.width() + right.width());
    let title = fit(&n.title, room);
    let pad = room.saturating_sub(title.width());
    Line::from(vec![
        Span::raw(lead),
        Span::raw(title),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ])
}
