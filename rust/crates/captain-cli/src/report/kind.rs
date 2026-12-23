//! How a terminal shows what time was spent on.

use super::{Kind, Tone};

/// Every icon is two cells wide in every terminal, so the columns after it line up.
pub(super) fn icon(k: Kind) -> &'static str {
    match k {
        Kind::Llm => "🧠",
        Kind::Tool => "🔧",
        Kind::Subagent => "🤖",
        Kind::WaitPerson => "✋",
        Kind::Captain => "🧭",
        Kind::Idle => "💤",
    }
}

pub(super) fn name(k: Kind) -> &'static str {
    match k {
        Kind::Llm => "LLM",
        Kind::Tool => "脚本·工具",
        Kind::Subagent => "子 agent",
        Kind::WaitPerson => "等人",
        Kind::Captain => "Captain",
        Kind::Idle => "空闲",
    }
}

/// The bar's glyph when there is no colour to tell kinds apart.
pub(super) fn glyph(k: Kind) -> char {
    match k {
        Kind::Llm => '█',
        Kind::Tool => '▓',
        Kind::Subagent => '▒',
        Kind::WaitPerson => '░',
        Kind::Captain => '▪',
        Kind::Idle => '·',
    }
}

pub(super) fn tone(k: Kind) -> Tone {
    match k {
        Kind::Llm => Tone::Llm,
        Kind::Tool => Tone::Tool,
        Kind::Subagent => Tone::Subagent,
        Kind::WaitPerson => Tone::Wait,
        Kind::Captain => Tone::Captain,
        Kind::Idle => Tone::Idle,
    }
}
