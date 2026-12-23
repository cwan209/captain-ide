//! How a terminal shows what time was spent on.

use super::{Kind, Lang, Tone};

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

pub(super) fn name(k: Kind, lang: Lang) -> &'static str {
    match k {
        Kind::Llm => "LLM",
        Kind::Tool => lang.t("脚本·工具", "scripts and tools"),
        Kind::Subagent => lang.t("子 agent", "subagents"),
        Kind::WaitPerson => lang.t("等人", "waiting for you"),
        Kind::Captain => "Captain",
        Kind::Idle => lang.t("空闲", "idle"),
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
