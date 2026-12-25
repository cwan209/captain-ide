//! The file of a plan's mockup (`plan.setMockup`, protocol 1.73): kept in Quoll's home under its
//! hash, so what the person approved can be read by every agent of the tree and never changes, also
//! when the leader makes another version. The leader's own copy is in a folder that goes with its run.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_core::domains::plans::{MockupPage, PlanMockup, PlanResult, SetMockupParams};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::domain::{Call, Registry};
use crate::store::Store;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetParams {
    id: String,
    html: Option<String>,
    #[serde(default)]
    pages: Vec<MockupPage>,
    without: Option<String>,
    expect_version: i64,
}

#[derive(Debug, Deserialize)]
struct FileParams {
    id: String,
    hash: Option<String>,
}

#[derive(Debug, Serialize)]
struct FileResult {
    path: PathBuf,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pages: Vec<MockupPage>,
}

fn file_of(home: &Path, hash: &str) -> PathBuf {
    home.join("mockups").join(format!("{hash}.html"))
}

fn refused(message: impl Into<String>, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, message).with_hint(hint)
}

/// The app shows the file with the network shut off, and a page button does nothing when the file
/// does not know its hash. Both are found out here, not by the person.
fn check(html: &str, pages: &[MockupPage]) -> Result<(), CaptainError> {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<html") && !lower.contains("<body") {
        return Err(refused(
            "the mockup is not an HTML page",
            "give the file itself: --html-file mockup.html",
        ));
    }
    let loads = [
        "src=\"http",
        "src='http",
        "src=\"//",
        "url(http",
        "url(\"http",
        "url('http",
        "@import",
    ];
    let link = lower.split("<link").skip(1).any(|l| {
        let tag = l.split('>').next().unwrap_or(l);
        tag.contains("//")
    });
    if link || loads.iter().any(|l| lower.contains(l)) {
        return Err(refused(
            "the mockup loads something from the web, and the person sees it without a connection",
            "put styles and scripts into the file, draw pictures as inline SVG, and use the fonts of the system",
        ));
    }
    if let Some(word) = placeholder(&lower) {
        return Err(refused(
            format!(
                "the mockup shows a placeholder (\"{word}\"), and the person judges the page as it stands"
            ),
            "put a fitting picture there (a photo as `data:`, or a drawn SVG that could stay) or the real words",
        ));
    }
    for p in pages {
        let name = p.at.trim_start_matches('#');
        if !html.contains(name) {
            return Err(refused(
                format!("the file has no page {}", p.at),
                "each page in `pages` is shown by its hash: read location.hash when the file loads and on hashchange",
            ));
        }
    }
    Ok(())
}

/// What stands where a picture or a text is missing. A field's own `placeholder` is none, so only the
/// words between the tags count. Luke's first website kept such labels to the end (12/25).
fn placeholder(lower: &str) -> Option<&'static str> {
    const WORDS: &[&str] = &[
        "lorem ipsum",
        "placeholder",
        "photo here",
        "image here",
        "picture here",
        "占位",
        "图片待",
        "照片待",
        "此处放",
        "这里放",
    ];
    let mut shown = lower.to_owned();
    for (from, to) in [
        ("<script", "</script"),
        ("<style", "</style"),
        ("<!--", "-->"),
    ] {
        while let Some(at) = shown.find(from) {
            let end = shown[at..]
                .find(to)
                .map_or(shown.len(), |n| at + n + to.len());
            shown.replace_range(at..end, "");
        }
    }
    let texts = shown
        .split('<')
        .map(|s| s.split_once('>').map_or(s, |(_, text)| text));
    let text: String = texts.collect::<Vec<_>>().join(" ");
    WORDS.iter().find(|w| text.contains(*w)).copied()
}

/// Beside its place first, so that a stop half-way leaves no broken file under a hash that is right.
fn keep(home: &Path, hash: &str, html: &str) -> io::Result<()> {
    let to = file_of(home, hash);
    if to.exists() {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let half = to.with_extension("part");
    std::fs::write(&half, html)?;
    std::fs::rename(half, to)
}

fn internal(what: &str, e: &io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("{what}: {e}"))
}

fn set(store: &Store, home: &Path, call: &Call, p: SetParams) -> Result<PlanResult, CaptainError> {
    let hash = match &p.html {
        Some(html) => {
            check(html, &p.pages)?;
            let hash = hex(html.as_bytes());
            keep(home, &hash, html).map_err(|e| internal("cannot keep the mockup", &e))?;
            Some(hash)
        }
        None => None,
    };
    let p = SetMockupParams {
        id: p.id,
        mockup: PlanMockup {
            hash,
            pages: p.pages,
            without: p.without,
        },
        expect_version: p.expect_version,
    };
    store.command(call, |c, ctx| c.plan_set_mockup(ctx, &p))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// The kept file of a task's mockup, the newest one without `hash`.
pub(crate) fn kept(
    store: &Store,
    home: &Path,
    id: &str,
    hash: Option<String>,
) -> Result<PathBuf, CaptainError> {
    let p = FileParams {
        id: id.to_owned(),
        hash,
    };
    file(store, home, &p).map(|f| f.path)
}

fn file(store: &Store, home: &Path, p: &FileParams) -> Result<FileResult, CaptainError> {
    let now = store
        .query(|c| c.plan_get(&p.id))?
        .plan
        .and_then(|p| p.mockup)
        .unwrap_or_default();
    let pages = if p.hash.is_none() || p.hash == now.hash {
        now.pages
    } else {
        Vec::new()
    };
    let missing = || CaptainError::new(ErrorCode::NotFound, format!("{} has no such mockup", p.id));
    let hash = p.hash.clone().or(now.hash).ok_or_else(missing)?;
    let path = file_of(home, &hash);
    if !path.is_file() {
        return Err(missing());
    }
    Ok(FileResult { path, pages })
}

pub(crate) fn register(
    reg: &mut Registry,
    store: &Arc<Store>,
    home: &Path,
) -> Result<(), CaptainError> {
    let (s, h) = (Arc::clone(store), home.to_owned());
    reg.sync("plan.setMockup", move |p: SetParams, call: &Call| {
        set(&s, &h, call, p)
    })?;
    let (s, h) = (Arc::clone(store), home.to_owned());
    reg.sync("plan.mockupFile", move |p: FileParams, _: &Call| {
        file(&s, &h, &p)
    })
}

#[cfg(test)]
mod tests {
    use captain_core::RunRole;
    use serde_json::json;

    use super::*;
    use crate::domain::CallOptions;
    use crate::testkit::Harness;

    fn page(at: &str) -> Vec<MockupPage> {
        vec![MockupPage {
            title: "Home".into(),
            at: at.into(),
        }]
    }

    #[test]
    fn a_mockup_works_without_a_connection_and_knows_its_pages() {
        let ok = "<html><body data-v=home><a href=\"https://x.example\">x</a></body></html>";
        assert!(check(ok, &page("#home")).is_ok());
        let field = "<html><style>.placeholder{}</style><input placeholder=\"home\">";
        assert!(check(field, &page("#home")).is_ok());
        // What the guide asks for where a fact about the person is missing.
        let open = "<html><h1 id=home>[your name]</h1><p>[每节课价格]</p><small>示例照片</small>";
        assert!(check(open, &page("#home")).is_ok());
        assert!(check(ok, &page("#book")).is_err());
        assert!(check("# Home", &page("#Home")).is_err());
        for bad in [
            "<html><img src=\"https://x.example/a.png\">home",
            "<html><link rel=stylesheet href=//fonts.example/c>home",
            "<html><style>@import 'a.css'</style>home",
            "<html><p>home</p><div class=pic>老师照片（占位）</div>",
            "<html><p>home</p>Lorem <!-- x -->Ipsum",
        ] {
            assert!(check(bad, &page("#home")).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn an_old_version_can_still_be_read() {
        let h = Harness::new(true).await;
        let new = json!({"title": "Site", "brief": "b", "phase": "draft"});
        let id = h.ok("task.create", new).await["task"]["id"].clone();
        let l = h.agent(RunRole::Leader, id.as_str());
        let mut hashes = Vec::new();
        for (v, text) in ["one", "two"].into_iter().enumerate() {
            let p = json!({"id": id, "expectVersion": v, "html": format!("<html>home {text}"),
                "pages": [{"title": "Home", "at": "#home"}]});
            let r = h.call_as(&l, "plan.setMockup", p, CallOptions::default());
            hashes.push(r.await.unwrap()["plan"]["mockup"]["hash"].clone());
        }
        let now = h.ok("plan.mockupFile", json!({"id": id})).await;
        assert_eq!(now["pages"][0]["at"], "#home");
        let old = h
            .ok("plan.mockupFile", json!({"id": id, "hash": hashes[0]}))
            .await;
        for (file, text) in [(now, "two"), (old, "one")] {
            let path = file["path"].as_str().unwrap();
            let html = std::fs::read_to_string(path).unwrap();
            assert!(html.ends_with(text), "{html}");
        }
    }
}
