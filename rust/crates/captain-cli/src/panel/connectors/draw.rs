//! The connectors page: one block per connector, then the sign-in or typing area and the keys.

use ratatui::Frame;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use super::{Conn, Page, Purpose};
use crate::panel::sidebar::fit;

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// The state in words, coloured: what a person must do next reads from it.
#[must_use]
pub fn state_span(c: &Conn) -> Span<'static> {
    let (text, color) = match c.state.as_str() {
        "connected" => ("已连接", Color::Green),
        // Only the person can sign in.
        "needs_login" => ("未登录", Color::Red),
        "error" => ("出错", Color::Red),
        other => return Span::raw(other.to_owned()),
    };
    Span::styled(text, Style::default().fg(color))
}

/// `[x]1 captain [ ]2 leader …`: which roles get it, with the key that toggles each.
fn roles(c: &Conn) -> String {
    super::ROLES
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let on = if c.roles.iter().any(|x| x == r) {
                "x"
            } else {
                " "
            };
            format!("[{on}]{} {r}", i + 1)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn tools(c: &Conn) -> String {
    if c.auto_approve.is_empty() {
        // The proxy refuses every tool not listed (security review 12/19), so none = no tools.
        "允许的工具：无（没列出的工具 agent 一律用不了）".to_owned()
    } else {
        format!("允许的工具：{}", c.auto_approve.join(", "))
    }
}

impl Page {
    pub fn draw(&self, f: &mut Frame<'_>) {
        let area = f.area();
        let w = area.width.saturating_sub(2) as usize;
        let mut lines: Vec<Line<'_>> = Vec::new();
        if self.items.is_empty() {
            lines.push(Line::styled("还没有连接器。按 a 添加", dim()));
        }
        for (i, c) in self.items.iter().enumerate() {
            let sel = i == self.sel;
            let mark = if sel { "▸ " } else { "  " };
            let name_style = if sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{mark}{}", c.name), name_style),
                Span::raw("  "),
                state_span(c),
            ]));
            lines.push(Line::styled(fit(&format!("    {}", c.url), w), dim()));
            lines.push(Line::raw(fit(&format!("    给：{}", roles(c)), w)));
            lines.push(Line::raw(fit(&format!("    {}", tools(c)), w)));
            if let Some(e) = &c.last_error {
                lines.push(Line::styled(
                    format!("    {e}"),
                    Style::default().fg(Color::Red),
                ));
            }
        }
        lines.push(Line::raw(""));
        self.bottom(&mut lines);
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" 连接器 ({}) ", self.items.len())),
            ),
            area,
        );
    }

    fn bottom(&self, lines: &mut Vec<Line<'_>>) {
        // Above the input: pasting the return address is when the sign-in address still matters.
        if let Some((name, url)) = &self.login {
            lines.push(Line::raw(format!("在浏览器里登录 {name}：")));
            // Whole, not cut: a browser on another device needs every character of it.
            lines.push(Line::styled(url.clone(), Style::default().fg(Color::Cyan)));
            lines.push(Line::styled(
                "浏览器在别的设备上？登录后它会跳到一个打不开的 127.0.0.1 地址，按 p 把那个地址粘贴过来。",
                dim(),
            ));
            // The wrapped address above copies with line breaks and borders in it.
            lines.push(Line::styled(
                format!("要一行完整地址好复制：在 shell 里运行 capi connector login {name}"),
                dim(),
            ));
        }
        if let Some((purpose, text)) = &self.input {
            let ask = match purpose {
                Purpose::Paste => "粘贴登录后浏览器跳到的地址（…/oauth/callback?…）".to_owned(),
                Purpose::Tools(name) => format!(
                    "{name} 允许 agent 调用的工具，逗号或空格分隔；清空 = 一个都不允许，其余一律拒绝"
                ),
                Purpose::AddName => "新连接器的名字（小写字母开头，如 atlassian）".to_owned(),
                Purpose::AddUrl(name) => {
                    format!("{name} 的 MCP 地址（https://…，如 https://mcp.atlassian.com/v2/mcp）")
                }
            };
            lines.push(Line::raw(ask));
            lines.push(Line::raw(format!("> {text}█")));
            lines.push(Line::styled("⏎ 确定  Esc 取消  ^U 清空", dim()));
            return;
        }
        if let Some(name) = &self.armed {
            lines.push(Line::styled(
                format!("再按一次 D 移除 {name}：它的登录会删掉，agent 不能再用它的工具"),
                Style::default().fg(Color::Red),
            ));
        } else if let Some((text, error)) = &self.notice {
            lines.push(Line::styled(
                text.clone(),
                Style::default().fg(if *error { Color::Red } else { Color::Green }),
            ));
        }
        lines.push(Line::styled(
            "↑↓ 选  l 登录  p 粘贴回跳地址  t 工具  1-4 角色  a 添加  D D 移除  q 关",
            dim(),
        ));
    }
}
