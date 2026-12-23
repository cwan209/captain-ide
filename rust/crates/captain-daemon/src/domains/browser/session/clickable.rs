//! What a person can click or write in though its role does not say so: a table row, a sortable
//! header, a `<div>` with a handler, an editor without a role. The snapshot gave none of them a
//! ref, so an agent could read them and not use them (exploratory test 12/23).

use std::collections::HashSet;

use serde_json::{Value, json};

use super::Session;

impl Session {
    /// Backend ids of those elements, frames of the same site included. Empty when Chrome does not
    /// answer: the snapshot is still worth having.
    pub(super) async fn hands_on(&self, session: &str) -> HashSet<i64> {
        let params = json!({ "computedStyles": ["cursor"] });
        self.cdp
            .call("DOMSnapshot.captureSnapshot", params, Some(session))
            .await
            .map(|r| find(&r))
            .unwrap_or_default()
    }
}

fn list<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    v.pointer(path)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn index(v: Option<&Value>) -> Option<usize> {
    v.and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// One document's nodes, as parallel arrays.
struct Doc<'a> {
    strings: &'a [Value],
    names: &'a [Value],
    attributes: &'a [Value],
    parents: Vec<Option<usize>>,
    /// The hand of a link or button is shown over it.
    hand: Vec<bool>,
    /// It is laid out: not `display: none`.
    has_box: Vec<bool>,
    /// Elements with words directly in them.
    own_text: HashSet<usize>,
}

impl<'a> Doc<'a> {
    fn new(doc: &'a Value, strings: &'a [Value]) -> Self {
        let names = list(doc, "/nodes/nodeName");
        let mut parents: Vec<Option<usize>> = list(doc, "/nodes/parentIndex")
            .iter()
            .map(|p| index(Some(p)))
            .collect();
        parents.resize(names.len(), None);
        let mut me = Self {
            strings,
            names,
            attributes: list(doc, "/nodes/attributes"),
            parents,
            hand: vec![false; names.len()],
            has_box: vec![false; names.len()],
            own_text: HashSet::new(),
        };
        let styles = list(doc, "/layout/styles");
        for (at, style) in list(doc, "/layout/nodeIndex").iter().zip(styles) {
            let cursor = me.text(style.get(0));
            if let Some(i) = index(Some(at)).filter(|i| *i < names.len()) {
                me.hand[i] = cursor == "pointer";
                me.has_box[i] = true;
            }
        }
        let words = list(doc, "/nodes/nodeValue").iter().enumerate();
        me.own_text = words
            .filter(|(i, v)| {
                me.names
                    .get(*i)
                    .is_some_and(|n| me.text(Some(n)) == "#text")
                    && !me.text(Some(v)).trim().is_empty()
            })
            .filter_map(|(i, _)| me.parents.get(i).copied().flatten())
            .collect();
        me
    }

    fn text(&self, at: Option<&Value>) -> &'a str {
        index(at)
            .and_then(|i| self.strings.get(i))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    fn name(&self, i: usize) -> &'a str {
        self.text(self.names.get(i))
    }

    fn is_element(&self, i: usize) -> bool {
        // The page itself often listens for everything on it.
        let name = self.name(i);
        !(name.starts_with('#') || name.starts_with("::") || matches!(name, "HTML" | "BODY"))
    }

    fn attribute(&self, i: usize, name: &str) -> Option<&'a str> {
        let all = self.attributes.get(i).and_then(Value::as_array)?;
        let mut pairs = all.chunks(2);
        let of = pairs.find(|kv| self.text(kv.first()) == name)?;
        Some(self.text(of.get(1)))
    }

    fn is_editor(&self, i: usize) -> bool {
        self.attribute(i, "contenteditable")
            .is_some_and(|v| v != "false")
    }

    /// The labels of the page's fields that have a box (`shown`), or have none.
    fn labels_of(&self, shown: bool) -> HashSet<usize> {
        let of = || (0..self.names.len()).filter(|i| self.has_box[*i] == shown);
        let ids: HashSet<&str> = of().filter_map(|i| self.attribute(i, "id")).collect();
        let around: HashSet<usize> = of()
            .filter(|i| {
                let field = self.name(*i);
                matches!(field, "INPUT" | "SELECT" | "TEXTAREA" | "BUTTON")
            })
            .filter_map(|i| self.above(i).find(|p| self.name(*p) == "LABEL"))
            .collect();
        (0..self.names.len())
            .filter(|i| self.has_box[*i] && self.name(*i) == "LABEL")
            .filter(|i| match self.attribute(*i, "for") {
                Some(id) if !id.is_empty() => ids.contains(id),
                _ => around.contains(i),
            })
            .collect()
    }

    fn has_own_text(&self, i: usize) -> bool {
        self.own_text.contains(&i)
    }

    fn above(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.parents.get(i).copied().flatten(), |p| {
            self.parents.get(*p).copied().flatten()
        })
    }
}

fn find(snapshot: &Value) -> HashSet<i64> {
    let strings = list(snapshot, "/strings");
    let mut out = HashSet::new();
    for doc in list(snapshot, "/documents") {
        let d = Doc::new(doc, strings);
        let listens: Vec<usize> = list(doc, "/nodes/isClickable/index")
            .iter()
            .filter_map(|i| index(Some(i)))
            // A hidden checkbox takes clicks too, but only through its label.
            .filter(|i| d.has_box.get(*i) == Some(&true))
            .collect();
        // A list that listens for clicks on its items is not itself what one clicks; an item with
        // a cross to remove it is.
        let around: HashSet<usize> = listens.iter().flat_map(|i| d.above(*i)).collect();
        let listens: HashSet<usize> = listens
            .into_iter()
            .filter(|i| !around.contains(i) || d.has_own_text(*i))
            .collect();
        // A label whose field has a ref of its own says nothing new. Of a hidden checkbox the label
        // is what one clicks.
        let labels = d.labels_of(true);
        let hidden = d.labels_of(false);
        let ids = list(doc, "/nodes/backendNodeId");
        for (i, id) in ids.iter().enumerate().take(d.names.len()) {
            // What is inside inherits the hand.
            let hand = d.hand[i] && !d.above(i).next().is_some_and(|p| d.hand[p]);
            if d.is_element(i)
                && (hand || listens.contains(&i) || d.is_editor(i) || hidden.contains(&i))
                && !labels.contains(&i)
                && let Some(id) = id.as_i64()
            {
                out.insert(id);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(name, parent, hand, listens)`; backend ids are 100 and up.
    fn page(nodes: &[(&str, i64, bool, bool)]) -> Value {
        let mut strings = vec![json!("auto"), json!("pointer")];
        let mut names = Vec::new();
        for n in nodes {
            names.push(strings.len());
            strings.push(json!(n.0));
        }
        let each = |f: &dyn Fn(usize) -> Value| (0..nodes.len()).map(f).collect::<Vec<_>>();
        let listens: Vec<usize> = (0..nodes.len()).filter(|i| nodes[*i].3).collect();
        json!({ "strings": strings, "documents": [{
            "nodes": {
                "nodeName": names,
                "parentIndex": each(&|i| json!(nodes[i].1)),
                "backendNodeId": each(&|i| json!(100 + i)),
                "attributes": each(&|_| json!([])),
                "isClickable": { "index": listens },
            },
            "layout": {
                "nodeIndex": each(&|i| json!(i)),
                "styles": each(&|i| json!([i32::from(nodes[i].2)])),
            },
        }]})
    }

    #[test]
    fn the_outermost_hand_counts_and_a_container_that_listens_does_not() {
        let p = page(&[
            ("BODY", -1, false, true),
            ("DIV", 0, false, true), // an app's root, listening for all
            ("TR", 1, true, true),
            ("TD", 2, true, false),
            ("#text", 3, true, false),
            ("TH", 1, false, true),
            ("P", 1, false, false),
        ]);
        assert_eq!(find(&p), HashSet::from([102, 105]));
    }

    /// Attributes and words are set by hand: `at` is a node, `kv` its attribute.
    fn put(p: &mut Value, at: usize, kv: Option<(&str, &str)>, words: Option<&str>) {
        let strings = p["strings"].as_array_mut().unwrap();
        let mut add = |s: &str| {
            strings.push(json!(s));
            strings.len() - 1
        };
        let pair = kv.map(|(k, v)| json!([add(k), add(v)]));
        let words = words.map(|w| json!(add(w)));
        let nodes = &mut p["documents"][0]["nodes"];
        if let Some(pair) = pair {
            nodes["attributes"][at] = pair;
        }
        if let Some(words) = words {
            nodes["nodeValue"] = json!(vec![-1; at]);
            nodes["nodeValue"].as_array_mut().unwrap().push(words);
        }
    }

    #[test]
    fn an_item_with_a_cross_counts_and_so_does_the_cross() {
        let mut p = page(&[
            ("DIV", -1, false, true),
            ("LI", 0, false, true),
            ("SPAN", 1, false, true),
            ("#text", 1, false, false),
        ]);
        put(&mut p, 3, None, Some("Milk"));
        assert_eq!(find(&p), HashSet::from([101, 102]));
    }

    #[test]
    fn a_label_counts_for_a_hidden_field_only() {
        let page = |boxed: bool| {
            let mut p = page(&[
                ("INPUT", -1, false, false),
                ("LABEL", -1, true, true),
                ("LABEL", -1, false, false),
            ]);
            put(&mut p, 0, Some(("id", "a")), None);
            put(&mut p, 1, Some(("for", "a")), None);
            if !boxed {
                p["documents"][0]["layout"] = json!({"nodeIndex": [1, 2], "styles": [[0], [0]]});
            }
            find(&p)
        };
        assert_eq!(page(true), HashSet::new());
        assert_eq!(page(false), HashSet::from([101]));
    }

    #[test]
    fn an_odd_answer_finds_nothing() {
        assert_eq!(find(&json!({})), HashSet::new());
        let odd = json!({"strings": [], "documents": [{"nodes": {
            "nodeName": [7], "backendNodeId": [1, 2], "isClickable": {"index": [9]}}}]});
        assert_eq!(find(&odd), HashSet::new());
    }
}
