//! Prices each part of a session's opening prompt (1.35.0): what reading it in the first request
//! cost, and what reading it again from the cache in every later request cost. A tool never
//! called, or a skill list with no skill used, is context the session paid for and never needed.

use captain_adapters::{ContextKind, SessionContext};

use super::build::Seg;
use super::model::{RunContext, RunContextPart, SegmentKind, Tokens, Totals};

#[must_use]
pub fn context_of(
    ctx: &SessionContext,
    segs: &[Seg],
    totals: &Totals,
    cost: Option<f64>,
    read: f64,
) -> RunContext {
    let calls: Vec<Tokens> = segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Llm)
        .filter_map(|s| s.tokens)
        .collect();
    let whole = totals.tokens.weight(read);
    let share = |w: f64| {
        cost.filter(|_| whole > 0.0 && !calls.is_empty())
            .map(|c| round_usd(c * w / whole))
    };
    let first = calls.first().copied().unwrap_or_default();
    #[allow(clippy::cast_precision_loss)]
    let (total, warm) = (ctx.tokens as f64, first.cache_read.min(ctx.tokens) as f64);
    // What a token of the first request's cold part weighed: input and both cache writes mixed.
    let cold = Tokens {
        cache_read: 0,
        output: 0,
        ..first
    };
    #[allow(clippy::cast_precision_loss)]
    let cold_rate = cold.weight(read) / (cold.total_in() as f64).max(1.0);
    // Later requests read the opening prompt again from the cache, as far as the cache held it.
    #[allow(clippy::cast_precision_loss)]
    let held: f64 = calls
        .iter()
        .skip(1)
        .map(|c| c.cache_read.min(ctx.tokens) as f64)
        .sum();
    let any_skill = !ctx.skills_used.is_empty();
    let mut pos = 0.0;
    let mut unused = 0.0;
    let parts = ctx
        .parts
        .iter()
        .map(|p| {
            #[allow(clippy::cast_precision_loss)]
            let v = p.tokens as f64;
            // The cache covers a prefix: the part's tokens inside it were read, the rest written.
            let hot = (pos + v).min(warm).max(pos) - pos;
            pos += v;
            let start = hot * read + (v - hot) * cold_rate;
            let carry = if total > 0.0 {
                held * read * v / total
            } else {
                0.0
            };
            let used = match p.kind {
                // Claude Code's placeholder for deferred tools cannot be called: not waste.
                ContextKind::Tool if p.name == "DeferredToolPlaceholder" => None,
                ContextKind::Tool => Some(ctx.tools_called.contains_key(&p.name)),
                ContextKind::Attachment if p.name == "skill list" => Some(any_skill),
                _ => None,
            };
            if used == Some(false) {
                unused += start + carry;
            }
            RunContextPart {
                kind: p.kind,
                name: p.name.clone(),
                tokens: p.tokens,
                start_usd: share(start),
                carry_usd: share(carry),
                used,
            }
        })
        .collect();
    RunContext {
        tokens: ctx.tokens,
        parts,
        unused_usd: share(unused),
        skills_listed: ctx.skills_listed.clone(),
        skills_used: ctx.skills_used.keys().cloned().collect(),
    }
}

fn round_usd(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use captain_adapters::ContextPart;

    use super::*;

    fn llm(cache_read: u64, cache_write: u64) -> Seg {
        let mut s = Seg::new(SegmentKind::Llm, 0, 1, "reply");
        s.tokens = Some(Tokens {
            input: 0,
            output: 100,
            cache_read,
            cache_write,
            cache_write_1h: cache_write,
        });
        s
    }

    fn part(kind: ContextKind, name: &str, tokens: u64) -> ContextPart {
        ContextPart {
            kind,
            name: name.into(),
            tokens,
        }
    }

    #[test]
    fn unused_tools_and_an_unused_skill_list_are_priced_start_and_carry() {
        let ctx = SessionContext {
            tokens: 20_000,
            parts: vec![
                part(ContextKind::Tool, "Bash", 4_000),
                part(ContextKind::Tool, "NotebookEdit", 2_000),
                part(ContextKind::System, "Claude Code system prompt", 9_000),
                part(ContextKind::Tool, "DeferredToolPlaceholder", 1_000),
                part(ContextKind::Attachment, "skill list", 4_000),
            ],
            tools_called: BTreeMap::from([("Bash".into(), 3)]),
            skills_listed: vec!["pdf".into()],
            skills_used: BTreeMap::new(),
        };
        // The first 6k (the tools) were warm; then 9 more requests read the prompt again.
        let mut segs = vec![llm(6_000, 14_000)];
        segs.extend((0..9).map(|_| llm(21_000, 500)));
        let mut t = Totals::default();
        for s in &segs {
            t.tokens.add(&s.tokens.unwrap());
        }
        let c = context_of(&ctx, &segs, &t, Some(1.0), 0.1);
        let by: BTreeMap<_, _> = c.parts.iter().map(|p| (p.name.as_str(), p)).collect();
        assert_eq!(by["Bash"].used, Some(true));
        assert_eq!(by["NotebookEdit"].used, Some(false));
        assert_eq!(by["skill list"].used, Some(false));
        assert_eq!(by["Claude Code system prompt"].used, None);
        assert_eq!(by["DeferredToolPlaceholder"].used, None);
        // Warm tools cost a tenth of a cold part of the same size to start.
        let warm = by["NotebookEdit"].start_usd.unwrap();
        let cold = by["skill list"].start_usd.unwrap();
        assert!(cold > 15.0 * warm, "{warm} {cold}");
        let unused = c.unused_usd.unwrap();
        let sum: f64 = ["NotebookEdit", "skill list"]
            .iter()
            .map(|n| by[n].start_usd.unwrap() + by[n].carry_usd.unwrap())
            .sum();
        assert!((unused - sum).abs() < 0.001, "{unused} {sum}");
        assert!(c.skills_used.is_empty());
    }

    #[test]
    fn cache_reads_are_priced_per_model() {
        use super::super::model::read_ratio;
        assert!((read_ratio("claude-sonnet-5-6") - 0.05).abs() < 1e-9);
        assert!((read_ratio("claude-opus-5-5") - 0.05).abs() < 1e-9);
        assert!((read_ratio("claude-haiku-5-5") - 0.1).abs() < 1e-9);
        assert!((read_ratio("claude-fable-5-2") - 0.025).abs() < 1e-9);
        assert!((read_ratio("") - 0.05).abs() < 1e-9);
    }

    #[test]
    fn without_a_cost_the_parts_have_no_price() {
        let ctx = SessionContext {
            tokens: 1_000,
            parts: vec![part(ContextKind::Brief, "brief", 1_000)],
            ..SessionContext::default()
        };
        let c = context_of(&ctx, &[llm(0, 1_000)], &Totals::default(), None, 0.1);
        assert_eq!(c.parts[0].start_usd, None);
        assert_eq!(c.unused_usd, None);
    }
}
