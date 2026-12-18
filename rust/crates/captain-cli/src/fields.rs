//! How a command-line token becomes a param value, derived from the snapshot's JSON Schema of the
//! method's params (never written per method). The TS `capi` derives the same from zod
//! (`packages/cli/src/fields.ts`); the snapshot is that zod schema in JSON Schema form.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum ValueKind {
    String,
    Number,
    Boolean,
    Enum(Vec<String>),
    Array {
        element: Box<ValueKind>,
        element_schema: Value,
    },
    /// Objects, unions, records, anything else: given as JSON (or a registered shorthand).
    Json,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldInfo {
    pub value: ValueKind,
    pub optional: bool,
    pub nullable: bool,
    /// The schema with `null` alternatives removed, used for nested fields and shorthands.
    pub base: Value,
}

fn is_null_schema(s: &Value) -> bool {
    s.get("type").and_then(Value::as_str) == Some("null")
}

/// Strip a `null` alternative: `{type: [T, "null"]}` or `anyOf/oneOf: [X, {type: null}]`.
fn unwrap_nullable(schema: &Value) -> (Value, bool) {
    if let Some(types) = schema.get("type").and_then(Value::as_array)
        && types.iter().any(|t| t == "null")
    {
        let rest: Vec<Value> = types.iter().filter(|t| *t != "null").cloned().collect();
        let mut s = schema.clone();
        if let Some(o) = s.as_object_mut() {
            o.insert(
                "type".into(),
                if rest.len() == 1 {
                    rest[0].clone()
                } else {
                    Value::Array(rest)
                },
            );
        }
        return (s, true);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(alts) = schema.get(key).and_then(Value::as_array)
            && alts.iter().any(is_null_schema)
        {
            let rest: Vec<Value> = alts
                .iter()
                .filter(|a| !is_null_schema(a))
                .cloned()
                .collect();
            let base = if rest.len() == 1 {
                rest[0].clone()
            } else {
                let mut m = Map::new();
                m.insert(key.into(), Value::Array(rest));
                Value::Object(m)
            };
            return (base, true);
        }
    }
    (schema.clone(), false)
}

#[must_use]
pub fn describe_field(schema: &Value, optional: bool) -> FieldInfo {
    let (base, nullable) = unwrap_nullable(schema);
    FieldInfo {
        value: kind_of(&base),
        optional,
        nullable,
        base,
    }
}

fn kind_of(s: &Value) -> ValueKind {
    if let Some(options) = s.get("enum").and_then(Value::as_array) {
        return ValueKind::Enum(options.iter().map(scalar_text).collect());
    }
    if let Some(c) = s.get("const") {
        return ValueKind::Enum(vec![scalar_text(c)]);
    }
    match s.get("type").and_then(Value::as_str) {
        Some("string") => return ValueKind::String,
        Some("number" | "integer") => return ValueKind::Number,
        Some("boolean") => return ValueKind::Boolean,
        Some("array") => {
            let items = s.get("items").cloned().unwrap_or(Value::Bool(true));
            let inner = describe_field(&items, false);
            return ValueKind::Array {
                element: Box::new(inner.value),
                element_schema: inner.base,
            };
        }
        _ => {}
    }
    // `user | captain | leader:r_…` is typed as plain text, not JSON.
    for key in ["anyOf", "oneOf"] {
        if let Some(alts) = s.get(key).and_then(Value::as_array)
            && !alts.is_empty()
            && alts.iter().all(|a| {
                matches!(
                    describe_field(a, false).value,
                    ValueKind::String | ValueKind::Enum(_)
                )
            })
        {
            return ValueKind::String;
        }
    }
    ValueKind::Json
}

fn scalar_text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// The fields of an object schema, in schema order, with whether each is optional.
#[must_use]
pub fn object_shape(schema: &Value) -> Option<Vec<(String, Value, bool)>> {
    let (base, _) = unwrap_nullable(schema);
    let props = base.get("properties")?.as_object()?;
    let required: Vec<&str> = base
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    Some(
        props
            .iter()
            .map(|(k, v)| (k.clone(), v.clone(), !required.contains(&k.as_str())))
            .collect(),
    )
}

#[must_use]
pub fn type_label(v: &ValueKind) -> String {
    match v {
        ValueKind::String => "string".into(),
        ValueKind::Number => "number".into(),
        ValueKind::Boolean => "boolean".into(),
        ValueKind::Enum(o) => o.join("|"),
        ValueKind::Array { element, .. } => format!("{}...", type_label(element)),
        ValueKind::Json => "json".into(),
    }
}

/// `expectVersion` → `expect-version`.
#[must_use]
pub fn kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_from_schema() {
        let f = describe_field(&json!({"type": ["string", "null"]}), true);
        assert_eq!(
            (f.value, f.nullable, f.optional),
            (ValueKind::String, true, true)
        );
        let f = describe_field(
            &json!({"anyOf": [{"enum": ["S", "M"], "type": "string"}, {"type": "null"}]}),
            false,
        );
        assert_eq!(f.value, ValueKind::Enum(vec!["S".into(), "M".into()]));
        assert!(f.nullable);
        assert_eq!(
            describe_field(&json!({"type": "integer"}), false).value,
            ValueKind::Number
        );
        assert_eq!(
            describe_field(
                &json!({"anyOf": [{"type": "string"}, {"const": "user"}]}),
                false
            )
            .value,
            ValueKind::String
        );
        assert_eq!(
            describe_field(&json!({"type": "object"}), false).value,
            ValueKind::Json
        );
        assert!(matches!(
            describe_field(
                &json!({"type": "array", "items": {"type": "string"}}),
                false
            )
            .value,
            ValueKind::Array { .. }
        ));
    }

    #[test]
    fn kebab_case() {
        assert_eq!(kebab("expectVersion"), "expect-version");
        assert_eq!(kebab("id"), "id");
    }
}
