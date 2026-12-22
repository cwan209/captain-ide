//! Whether an SQL statement only reads, across dialects nobody named: known words and functions
//! only. A statement this does not follow counts as a write.

use super::listed;

/// First words that make a text a statement (or a GraphQL operation) rather than words to search.
const STARTS: &str = "\
    select with show describe desc explain values table insert update delete merge replace \
    upsert create drop alter truncate rename grant revoke call exec execute begin start commit \
    rollback set use copy put remove load unload export import do declare vacuum analyze refresh \
    lock kill attach detach pragma mutation subscription system comment reindex notify listen \
    discard checkpoint reassign shutdown backup restore deny dbcc undrop optimize cluster reset \
    install";

const READS: &str = "select with show describe desc explain values";

/// Words no plain read contains outside quotes. `into` writes a table or a file (`SELECT … INTO`),
/// `for update` takes locks.
const CHANGES: &str = "\
    insert update delete merge upsert create drop alter truncate grant revoke call exec execute \
    into outfile dumpfile copy lock begin commit declare vacuum refresh attach pragma set \
    shutdown kill backup restore reconfigure deny bulk dbcc";

/// Functions that only compute, and words that take a parenthesis without being one. A name not
/// listed may do anything (`pg_terminate_backend`, `nextval`, a function of the database's own).
const FUNCTIONS: &str = "\
    abs all and any any_value approx_count_distinct array array_agg array_length as avg between \
    bigint by cardinality case cast ceil ceiling char char_length coalesce concat concat_ws \
    count count_if countif cube current_date current_timestamp date date_add date_diff date_part \
    date_sub date_trunc dateadd datediff datetime day decimal dense_rank distinct else except \
    exists extract filter first_value flatten floor format_date format_timestamp from \
    from_unixtime greatest group group_concat grouping having hour if iff ifnull in int integer \
    intersect interval is isnull join json_extract json_extract_scalar json_value lag last_value \
    lateral lead least left len length like limit listagg ln log lower lpad ltrim max median min \
    minute mod month not now ntile nullif numeric nvl offset on or over parse_date parse_json \
    partition percentile_cont position power quarter rank regexp_contains regexp_extract \
    regexp_like regexp_replace replace right rollup round row row_number rpad rtrim safe_cast \
    safe_divide second select sign split split_part sqrt stddev string_agg struct strpos substr \
    substring sum then time timestamp timestamp_diff timestamp_trunc to_char to_date to_number \
    to_timestamp trim trunc try_cast union unnest upper using values varchar variance week when \
    where with year";

/// `text` reads as a statement to run, not as words.
#[must_use]
pub fn is_statement(text: &str) -> bool {
    // A comment or a bracket first is how a statement starts, never how a search does.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    text.starts_with("--")
        || text.starts_with("/*")
        || text.starts_with(['(', ';', '{', '#'])
        || first_word(text).is_some_and(|w| listed(STARTS, &w))
}

fn first_word(text: &str) -> Option<String> {
    let w: String = text
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!w.is_empty()).then(|| w.to_ascii_lowercase())
}

#[must_use]
pub fn only_reads(text: &str) -> bool {
    let Some(tokens) = tokens(text) else {
        return false;
    };
    let mut start = tokens.iter().skip_while(|t| *t == "(");
    let reads = start.next().is_some_and(|t| listed(READS, t));
    // One statement; a last `;` may close it.
    let body = tokens.strip_suffix(&[";".to_owned()]).unwrap_or(&tokens);
    reads
        && !body.iter().any(|t| t == ";" || listed(CHANGES, t))
        && body.windows(2).enumerate().all(|(i, w)| {
            let call = w[1] == "(" && is_word(&w[0]);
            // `with recent (id) as (…)`: a name of the statement's own.
            let named = i > 0 && matches!(body[i - 1].as_str(), "with" | "recursive" | "," | "as");
            // `"f"(1)`, and `[f](1)` in SQL Server.
            let quoted = w[1] == "(" && (w[0] == QUOTED || w[0] == "]");
            !quoted && (!call || listed(FUNCTIONS, &w[0]) || (named && as_follows(body, i + 1)))
        })
}

/// After the bracket that opens at `open`, the statement goes on with `as (`.
fn as_follows(tokens: &[String], open: usize) -> bool {
    let mut depth = 0_usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match t.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return tokens.get(i + 1).is_some_and(|t| t == "as")
                && tokens.get(i + 2).is_some_and(|t| t == "(");
        }
    }
    false
}

/// Stands for a quoted name, which may be a function's.
const QUOTED: &str = "\"";

fn is_word(t: &str) -> bool {
    t.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

/// Words in lower case and single signs, without comments and with quoted text blanked. `None`
/// where dialects read the text differently: backslashes, `$$` quoting, MySQL's `/*! … */` code,
/// `#` comments, and quotes or comments left open.
fn tokens(text: &str) -> Option<Vec<String>> {
    if text.contains(['\\', '#', '$']) || text.contains("/*!") || text.contains("/*+") {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = text.trim_start_matches('\u{feff}');
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("--") {
            // MySQL needs a space after `--`; without one it is arithmetic there.
            if !r.is_empty() && !r.starts_with(char::is_whitespace) {
                return None;
            }
            rest = r.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(r) = rest.strip_prefix("/*") {
            let (inside, after) = r.split_once("*/")?;
            // Some dialects nest comments, others do not.
            if inside.contains("/*") {
                return None;
            }
            rest = after;
        } else if matches!(c, '\'' | '"' | '`') {
            let (_, after) = rest[1..].split_once(c)?;
            // A doubled quote is one inside the text: the next round reads on from it.
            out.push(if c == '\'' { "'" } else { QUOTED }.to_owned());
            rest = after;
        } else if c.is_alphanumeric() || c == '_' {
            let end = rest
                .find(|x: char| !(x.is_alphanumeric() || x == '_'))
                .unwrap_or(rest.len());
            out.push(rest[..end].to_lowercase());
            rest = &rest[end..];
        } else {
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_reads() {
        for sql in [
            "SELECT 1",
            "select a, count(*) from t where b in (1, 2) group by a order by 2 desc limit 10;",
            "-- how many\nSELECT count(DISTINCT id) FROM `p.d.t` WHERE note = 'drop; delete'",
            "WITH a (id) AS (SELECT 1), b AS (SELECT 2) SELECT * FROM a JOIN b USING (id)",
            "(select 1) union all (select 2)",
            "select row_number() over (partition by a order by b) from t",
            "select 'it''s fine', \"Order\" from \"T\"",
            "show tables",
            "describe table t",
            "EXPLAIN SELECT * FROM t",
        ] {
            assert!(is_statement(sql) && only_reads(sql), "{sql}");
        }
    }

    #[test]
    fn writes_and_the_unclear() {
        for sql in [
            "",
            "delete from t",
            "SELECT 1; DELETE FROM t",
            "select 1;; ;",
            "with d as (delete from t returning *) select * from d",
            "select * into backup from t",
            "select * from t into outfile '/tmp/x'",
            "select * from t for update",
            "explain analyze delete from t",
            "select pg_terminate_backend(1)",
            "select nextval('s')",
            "select public.do_it()",
            "select \"do_it\"()",
            "select do_it (1)",
            "select [do_it](1)",
            "select 1 shutdown",
            "select system$cancel_all_queries()",
            "select /*! 1; drop table t */ 1",
            "select 1 --1; delete from t",
            "select 'a\\'; delete from t; --'",
            "select $$x$$",
            "select 1 /* /* */ delete from t */",
            "select 'open",
            "with x (id) select do_it(1)",
            "table t",
            "call p()",
            "use role admin",
        ] {
            assert!(!only_reads(sql), "{sql}");
        }
    }

    #[test]
    fn words_to_search_for_are_no_statement() {
        assert!(!is_statement("how do I page results"));
        assert!(is_statement("/* x */ delete from t"));
        assert!(is_statement("; drop table t"));
        assert!(is_statement("{ user { id } }"));
    }
}
