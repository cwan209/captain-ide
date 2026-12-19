//! `w` on the plan tab: PLAN.md's prose in the person's own editor (TUI.md §3). The page gives
//! the terminal to the editor and takes it back when it exits.

use std::io::Write as _;
use std::process::Command;

use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

/// `$VISUAL`, else `$EDITOR`, else `vi`, split on spaces (`code --wait` works).
#[must_use]
pub fn command(visual: Option<&str>, editor: Option<&str>) -> Vec<String> {
    let line = [visual, editor]
        .into_iter()
        .flatten()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("vi");
    line.split_whitespace().map(str::to_owned).collect()
}

/// Opens `text` in `cmd` and returns the file as saved. An editor that exits non-zero (`:cq`)
/// means "don't save".
pub fn edit(cmd: &[String], text: &str) -> Result<String, String> {
    let Some((program, args)) = cmd.split_first() else {
        return Err("没有设置编辑器（$EDITOR）".into());
    };
    let path = std::env::temp_dir().join(format!("captain-plan-{}.md", std::process::id()));
    std::fs::File::create(&path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("写不了临时文件：{e}"))?;
    let mut out = std::io::stdout();
    let _ = execute!(
        out,
        LeaveAlternateScreen,
        DisableMouseCapture,
        crossterm::cursor::Show
    );
    let _ = disable_raw_mode();
    let status = Command::new(program).args(args).arg(&path).status();
    let _ = enable_raw_mode();
    let _ = execute!(
        out,
        EnterAlternateScreen,
        EnableMouseCapture,
        crossterm::cursor::Hide
    );
    let saved = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(s) if s.success() => saved.map_err(|e| format!("读不回临时文件：{e}")),
        Ok(_) => Err("编辑器没有保存就退出了，正文没改".into()),
        Err(e) => Err(format!("打不开编辑器 {program}：{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_then_editor_then_vi() {
        assert_eq!(
            command(Some("code --wait"), Some("nano")),
            ["code", "--wait"]
        );
        assert_eq!(command(Some(" "), Some("nano")), ["nano"]);
        assert_eq!(command(None, None), ["vi"]);
    }
}
