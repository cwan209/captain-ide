//! The confirm page (TECH_DESIGN §22.6) on its own port, ported from the TS `confirmPageServer`.
//! It shows what the daemon knows (the method and the exact params the grant will cover) apart
//! from what the asking page wrote, and answers with a form POST that must come from this origin
//! and carry the page's token. No scripts at all: plain HTML and one form.

use std::sync::Arc;

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;

use crate::web::auth::{WebAuth, random_token};
use crate::web::confirm::WebConfirm;
use crate::web::server::{cookie_name, host_allowed, origin, read_cookie, with_base};

const MAX_FORM: usize = 4096;
const MAX_PARAMS_SHOWN: usize = 4000;

const PAGE_STYLE: &str = "body{font:15px/1.5 -apple-system,system-ui,sans-serif;max-width:42rem;margin:3rem auto;padding:0 1rem;color:#1d1d1f}
h1{font-size:1.25rem}code,pre{font:13px ui-monospace,Menlo,monospace}pre{background:#f4f4f6;padding:.75rem;border-radius:6px;white-space:pre-wrap;word-break:break-all}
.page{border-left:3px solid #c8c8d0;padding-left:.75rem;color:#555}.row{display:flex;gap:.75rem;margin-top:1.5rem}
button{font:inherit;padding:.5rem 1rem;border-radius:6px;border:1px solid #bbb;background:#fff;cursor:pointer}button.yes{background:#c62828;border-color:#c62828;color:#fff}";

#[derive(Clone)]
struct PageState {
    confirm: Arc<WebConfirm>,
    auth: Arc<WebAuth>,
    /// The app's port: the session cookie is named after it.
    app_port: u16,
    port: u16,
}

pub(crate) fn router(
    confirm: Arc<WebConfirm>,
    auth: Arc<WebAuth>,
    app_port: u16,
    port: u16,
) -> Router {
    let st = PageState {
        confirm,
        auth,
        app_port,
        port,
    };
    Router::new()
        .route("/confirm/{id}", any(confirm_route))
        .fallback(any(not_found))
        .with_state(st)
}

pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn reply(status: StatusCode, title: &str, inner: &str) -> Response {
    let nonce = random_token(18);
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{}</title><style nonce=\"{nonce}\">{PAGE_STYLE}</style></head><body>{inner}</body></html>",
        escape_html(title)
    );
    let csp = format!(
        "default-src 'none'; style-src 'nonce-{nonce}'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
    );
    let mut res = with_base((status, html).into_response());
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&csp) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // no-referrer would make the browser send `Origin: null` on the form POST, which the origin
    // check must refuse; same-origin keeps the real origin and still sends nothing elsewhere.
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    res
}

fn closed() -> Response {
    reply(
        StatusCode::GONE,
        "Captain",
        "<h1>This question is closed</h1><p>It was answered or expired.</p>",
    )
}

async fn not_found(State(st): State<PageState>, req: Request) -> Response {
    if host_allowed(req.headers(), st.port).is_none() {
        return reply(
            StatusCode::MISDIRECTED_REQUEST,
            "Captain",
            "<h1>Wrong host</h1>",
        );
    }
    reply(StatusCode::NOT_FOUND, "Captain", "<h1>Not found</h1>")
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn confirm_route(
    State(st): State<PageState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let Some(host) = host_allowed(req.headers(), st.port) else {
        return reply(
            StatusCode::MISDIRECTED_REQUEST,
            "Captain",
            "<h1>Wrong host</h1>",
        );
    };
    if !valid_id(&id) {
        return reply(StatusCode::NOT_FOUND, "Captain", "<h1>Not found</h1>");
    }
    if !st
        .auth
        .verify(read_cookie(req.headers(), &cookie_name(st.app_port)))
    {
        return reply(
            StatusCode::UNAUTHORIZED,
            "Captain",
            "<h1>Not signed in</h1><p>Run <code>capi open</code> first.</p>",
        );
    }
    if req.method() == Method::POST {
        // A form on any other page (the app's own included) is a different origin.
        if origin(req.headers()) != Some(format!("http://{host}").as_str()) {
            return reply(StatusCode::FORBIDDEN, "Captain", "<h1>Refused</h1>");
        }
        let form_type = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
        let body = if form_type {
            to_bytes(req.into_body(), MAX_FORM).await.ok()
        } else {
            None
        };
        let form = body.map(|b| url_form(&b)).unwrap_or_default();
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let yes = match get("decision") {
            Some("yes") => true,
            Some("no") => false,
            _ => return reply(StatusCode::BAD_REQUEST, "Captain", "<h1>Bad request</h1>"),
        };
        if !st.confirm.decide(&id, get("token").unwrap_or(""), yes) {
            return closed();
        }
        tracing::info!(
            id,
            decision = if yes { "yes" } else { "no" },
            "web confirm answered"
        );
        let text = if yes { "Confirmed" } else { "Cancelled" };
        return reply(
            StatusCode::OK,
            "Captain",
            &format!("<h1>{text}</h1><p>You can close this tab.</p>"),
        );
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        let mut res = with_base(StatusCode::METHOD_NOT_ALLOWED.into_response());
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, POST"));
        return res;
    }
    let Some(p) = st.confirm.pending(&id) else {
        return closed();
    };
    let params = serde_json::to_string_pretty(&p.ask.params).unwrap_or_else(|_| "null".into());
    let shown = if params.encode_utf16().count() > MAX_PARAMS_SHOWN {
        let cut: String = params.chars().take(MAX_PARAMS_SHOWN).collect();
        format!("{cut}…")
    } else {
        params
    };
    let method = escape_html(&p.ask.method);
    reply(
        StatusCode::OK,
        &format!("Confirm {}", p.ask.method),
        &format!(
            "<h1>Captain asks you to confirm</h1>
<p><code>{method}</code></p>
<p>Exactly this call, once, within 30 seconds:</p>
<pre>{}</pre>
<p>The page that asked says:</p>
<div class=\"page\"><p><strong>{}</strong></p><p>{}</p><p>{}</p></div>
<form method=\"post\" class=\"row\">
<input type=\"hidden\" name=\"token\" value=\"{}\">
<button class=\"yes\" name=\"decision\" value=\"yes\">Confirm {method}</button>
<button name=\"decision\" value=\"no\">Cancel</button>
</form>",
            escape_html(&shown),
            escape_html(&p.ask.title),
            escape_html(&p.ask.body),
            escape_html(&p.ask.action),
            escape_html(&p.token),
        ),
    )
}

/// `application/x-www-form-urlencoded` pairs, decoded as browsers encode them.
fn url_form(body: &[u8]) -> Vec<(String, String)> {
    let decode = |s: &str| -> String {
        let s = s.replace('+', " ");
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let (b'%', Some(v)) = (b, hex) {
                out.push(v);
                i += 3;
            } else {
                out.push(b);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    String::from_utf8_lossy(body)
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_forms() {
        assert_eq!(
            escape_html("<a href='x'>&\"</a>"),
            "&lt;a href=&#39;x&#39;&gt;&amp;&quot;&lt;/a&gt;"
        );
        assert_eq!(
            url_form(b"token=a%2Fb&decision=yes&x=1+2"),
            vec![
                ("token".into(), "a/b".into()),
                ("decision".into(), "yes".into()),
                ("x".into(), "1 2".into())
            ]
        );
        assert!(valid_id("abc_-9"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(""));
    }
}
