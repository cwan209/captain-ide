//! What a person reads in `capi help` (summary, examples) and which methods are plumbing rather
//! than commands. The snapshot carries only the wire contract, so this comes from the TS method
//! table via `node scripts/cli-meta.ts`; a test keeps both in step.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

const META_JSON: &str = include_str!("../cli-meta.json");

/// Methods a test build of the daemon serves but the snapshot leaves out (TS `TEST_ONLY_METHODS`).
pub const TEST_ONLY_METHODS: &[&str] = &["system.checkState", "system.clockAdvance"];

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MethodMeta {
    pub summary: String,
    pub examples: Vec<String>,
    pub hidden: bool,
}

#[derive(Debug, Default, Deserialize)]
struct Meta {
    methods: BTreeMap<String, MethodMeta>,
}

fn meta() -> &'static Meta {
    static META: OnceLock<Meta> = OnceLock::new();
    // The file is checked by this crate's tests, so a parse failure here cannot ship.
    META.get_or_init(|| serde_json::from_str(META_JSON).unwrap_or_default())
}

#[must_use]
pub fn method_meta(name: &str) -> MethodMeta {
    meta().methods.get(name).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use captain_protocol::Api;

    #[test]
    fn meta_covers_exactly_the_snapshot_methods() {
        let parsed: Meta = serde_json::from_str(META_JSON).unwrap();
        let mut in_meta: Vec<&str> = parsed
            .methods
            .keys()
            .map(String::as_str)
            .filter(|m| !TEST_ONLY_METHODS.contains(m))
            .collect();
        let mut in_snapshot: Vec<&str> = Api::get().unwrap().methods().map(|(n, _)| n).collect();
        in_meta.sort_unstable();
        in_snapshot.sort_unstable();
        assert_eq!(
            in_meta, in_snapshot,
            "run `node scripts/cli-meta.ts` after changing the method table"
        );
        assert!(parsed.methods.values().all(|m| !m.summary.is_empty()));
    }
}
