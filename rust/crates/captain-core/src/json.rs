//! JSON as the TS daemon wrote it. JS has one number type, so `JSON.stringify(1.0)` is `1`; serde
//! would write `1.0`. Floats that hold a whole number are written as integers, so results, event
//! payloads and idempotency hashes read the same whichever daemon wrote them.

use serde::{Deserialize, Deserializer, Serializer};
use serde_json::{Number, Value};

/// Largest integer a JS number holds exactly.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// The JSON number JS would write for `x`.
pub(crate) fn js_number(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() <= MAX_SAFE {
        // Exact: |x| ≤ 2^53 and whole.
        #[allow(clippy::cast_possible_truncation)]
        let i = x as i64;
        Value::Number(Number::from(i))
    } else {
        Number::from_f64(x).map_or(Value::Null, Value::Number)
    }
}

pub(crate) mod num {
    use super::{Deserialize, Deserializer, Serializer, js_number};
    use serde::Serialize;

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub(crate) fn serialize<S: Serializer>(x: &f64, s: S) -> Result<S::Ok, S::Error> {
        js_number(*x).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        f64::deserialize(d)
    }
}

pub(crate) mod opt_num {
    use super::{Deserialize, Deserializer, Serializer, js_number};
    use serde::Serialize;

    #[allow(clippy::ref_option)]
    pub(crate) fn serialize<S: Serializer>(x: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
        match x {
            Some(x) => js_number(*x).serialize(s),
            None => s.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
        Option::<f64>::deserialize(d)
    }
}

/// A patch field: absent (`None`), set to null (`Some(None)`) or set (`Some(Some(v))`). Use with
/// `#[serde(default, deserialize_with = "json::double_option")]`.
#[allow(clippy::option_option)]
pub(crate) fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// JSON with object keys sorted, as `stableStringify` in TS: `{a, b}` and `{b, a}` hash the same.
pub(crate) fn stable_stringify(v: &Value) -> String {
    match v {
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(stable_stringify).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let inner: Vec<String> = keys
                .into_iter()
                .filter_map(|k| {
                    map.get(k)
                        .map(|x| format!("{}:{}", Value::String(k.clone()), stable_stringify(x)))
                })
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Number(n) => n
            .as_f64()
            .filter(|_| !n.is_i64() && !n.is_u64())
            .map_or_else(|| n.to_string(), |f| js_number(f).to_string()),
        other => other.to_string(),
    }
}

/// JS `s.slice(0, n)`: the first `n` UTF-16 code units, never splitting a character.
pub(crate) fn js_prefix(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &s[..i];
        }
    }
    s
}

pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A list that a column holds as JSON text (or NULL) and everything else as a list.
pub(crate) fn list_or_text<'de, T, D>(d: D) -> Result<Vec<T>, D::Error>
where
    T: serde::de::DeserializeOwned,
    D: Deserializer<'de>,
{
    use serde::de::Error;
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::String(text) => serde_json::from_str(&text).map_err(D::Error::custom),
        list => serde_json::from_value(list).map_err(D::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn whole_floats_print_as_integers() {
        assert_eq!(js_number(1.0).to_string(), "1");
        assert_eq!(js_number(-3.0).to_string(), "-3");
        assert_eq!(js_number(1.5).to_string(), "1.5");
        assert_eq!(js_number(0.1 + 0.2).to_string(), "0.30000000000000004");
    }

    #[test]
    fn stable_stringify_sorts_keys() {
        let a = json!({"b": 1, "a": [1.0, {"d": null, "c": "x"}]});
        assert_eq!(
            stable_stringify(&a),
            r#"{"a":[1,{"c":"x","d":null}],"b":1}"#
        );
    }
}
