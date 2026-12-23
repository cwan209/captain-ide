//! `capi mcp`: Captain's MCP server on stdio, for clients that only start local programs (Claude
//! Desktop, editors). It holds no MCP logic: each line on stdin is one JSON-RPC message, sent by POST to
//! the daemon's own endpoint (`/captain/mcp` on the loopback web port) with the token in
//! `CAPTAIN_TOKEN`; each answer is written back as one line. Notifications get no line.

use std::io::{BufRead, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::Env;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::app::Ctx;
use crate::args::GlobalOpts;

pub const USAGE: &str = "capi mcp   (stdio; needs CAPTAIN_TOKEN from `capi token create`; \
CAPTAIN_MCP_URL overrides the daemon's endpoint)";

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";

/// What one POST came back with.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Status(u16, Vec<u8>),
    Unreachable(String),
}

pub trait Post {
    fn post(&self, headers: &[(String, String)], body: &[u8]) -> Answer;
}

#[derive(Debug)]
struct Http {
    url: String,
    agent: ureq::Agent,
}

impl Post for Http {
    fn post(&self, headers: &[(String, String)], body: &[u8]) -> Answer {
        let mut req = self.agent.post(&self.url);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        match req.send(body) {
            Ok(mut res) => {
                let status = res.status().as_u16();
                let bytes = res
                    .body_mut()
                    .with_config()
                    .limit(64 * 1024 * 1024)
                    .read_to_vec()
                    .unwrap_or_default();
                Answer::Status(status, bytes)
            }
            Err(e) => Answer::Unreachable(e.to_string()),
        }
    }
}

/// The daemon's endpoint: the same port rule as captaind's config.
#[must_use]
pub fn endpoint(env: &Env) -> String {
    if let Some(url) = env.get("CAPTAIN_MCP_URL").filter(|u| !u.is_empty()) {
        return url.to_owned();
    }
    let port = env
        .get("CAPTAIN_WEB_PORT")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(|| {
            if env.captain_home().ends_with(".captain") {
                4797
            } else {
                4798
            }
        });
    format!("http://127.0.0.1:{port}/captain/mcp")
}

/// `Mcp-Name` as 2026-07-28 "Value Encoding" wants it.
fn header_safe(value: &str) -> String {
    let plain = value.bytes().all(|b| (0x20..0x7f).contains(&b))
        && value.trim() == value
        && !(value.starts_with("=?base64?") && value.ends_with("?="));
    if plain {
        value.to_owned()
    } else {
        format!("=?base64?{}?=", STANDARD.encode(value))
    }
}

/// The headers the HTTP transport mirrors from a modern request's body.
#[must_use]
pub fn headers_for(token: &str, msg: &Value) -> Vec<(String, String)> {
    let mut h = vec![
        ("authorization".to_owned(), format!("Bearer {token}")),
        ("content-type".to_owned(), "application/json".to_owned()),
        (
            "accept".to_owned(),
            "application/json, text/event-stream".to_owned(),
        ),
    ];
    let version = msg
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get(VERSION_KEY))
        .and_then(Value::as_str);
    if let Some(v) = version {
        h.push(("mcp-protocol-version".into(), v.to_owned()));
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        h.push(("mcp-method".into(), method.to_owned()));
        if let Some(name) = msg.pointer("/params/name").and_then(Value::as_str) {
            h.push(("mcp-name".into(), header_safe(name)));
        }
    }
    h
}

fn rpc_error(id: &Value, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}})
}

/// One line in, at most one line out.
pub fn forward(post: &dyn Post, token: &str, line: &str) -> Option<String> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        let e = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}});
        return Some(e.to_string());
    };
    let id = msg.get("id").cloned();
    let answer = post.post(&headers_for(token, &msg), line.as_bytes());
    // A notification never gets a reply, whatever happened to it.
    let id = id?;
    match answer {
        Answer::Status(202, _) => None,
        Answer::Status(_, body) if serde_json::from_slice::<Value>(&body).is_ok() => {
            Some(String::from_utf8_lossy(&body).trim().to_owned())
        }
        Answer::Status(status, body) => {
            let text = String::from_utf8_lossy(&body);
            Some(rpc_error(&id, &format!("Captain answered {status}: {}", text.trim())).to_string())
        }
        Answer::Unreachable(why) => Some(
            rpc_error(
                &id,
                &format!("Captain's daemon is not reachable ({why}); is it running? `capi doctor`"),
            )
            .to_string(),
        ),
    }
}

pub fn serve(
    post: &dyn Post,
    token: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        if input.read_until(b'\n', &mut bytes)? == 0 {
            return Ok(());
        }
        // Bytes that are not UTF-8 get a parse error like any other bad line, not the server's end.
        let line = String::from_utf8_lossy(&bytes);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = forward(post, token, trimmed) {
            out.write_all(reply.as_bytes())?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
}

pub fn run(_args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let Some(token) = ctx.env.get("CAPTAIN_TOKEN").filter(|t| !t.is_empty()) else {
        return Err(
            CaptainError::new(ErrorCode::Usage, "capi mcp needs CAPTAIN_TOKEN")
                .with_hint("issue one with `capi token create <label>` and put its bearer value in the MCP client's env"),
        );
    };
    let token = token.to_owned();
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // 127.0.0.1 must never go through an HTTP proxy from the environment.
        .proxy(None)
        .build()
        .new_agent();
    let http = Http {
        url: endpoint(&ctx.env),
        agent,
    };
    let stdin = std::io::stdin();
    serve(&http, &token, &mut stdin.lock(), ctx.out)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("stdio: {e}")))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Fake {
        answer: fn() -> Answer,
        seen: RefCell<Vec<Vec<(String, String)>>>,
    }

    impl Post for Fake {
        fn post(&self, headers: &[(String, String)], _body: &[u8]) -> Answer {
            self.seen.borrow_mut().push(headers.to_vec());
            (self.answer)()
        }
    }

    fn fake(answer: fn() -> Answer) -> Fake {
        Fake {
            answer,
            seen: RefCell::default(),
        }
    }

    #[test]
    fn the_endpoint_follows_the_daemon_port_rule() {
        let real = Env::from_pairs([("HOME", "/h")]);
        assert_eq!(endpoint(&real), "http://127.0.0.1:4797/captain/mcp");
        let dev = Env::from_pairs([("HOME", "/h"), ("CAPTAIN_DEV", "1")]);
        assert_eq!(endpoint(&dev), "http://127.0.0.1:4798/captain/mcp");
        let port = Env::from_pairs([("HOME", "/h"), ("CAPTAIN_WEB_PORT", "5000")]);
        assert_eq!(endpoint(&port), "http://127.0.0.1:5000/captain/mcp");
        let url = Env::from_pairs([("CAPTAIN_MCP_URL", "http://127.0.0.1:9/x")]);
        assert_eq!(endpoint(&url), "http://127.0.0.1:9/x");
    }

    #[test]
    fn modern_requests_get_their_mirrored_headers() {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "任务", "_meta": {VERSION_KEY: "2026-07-28"}}});
        let h = headers_for("tk_1.s", &msg);
        let get = |k: &str| h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("authorization"), Some("Bearer tk_1.s"));
        assert_eq!(get("mcp-protocol-version"), Some("2026-07-28"));
        assert_eq!(get("mcp-method"), Some("tools/call"));
        assert_eq!(get("mcp-name"), Some("=?base64?5Lu75Yqh?="));
        let legacy = headers_for(
            "t",
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        );
        assert!(!legacy.iter().any(|(n, _)| n == "mcp-method"));
    }

    #[test]
    fn replies_pass_through_and_notifications_stay_silent() {
        let ok = fake(|| Answer::Status(200, br#"{"jsonrpc":"2.0","id":1,"result":{}}"#.to_vec()));
        let mut out = Vec::new();
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
        serve(&ok, "t", &mut input.as_bytes(), &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n"
        );
        assert_eq!(ok.seen.borrow().len(), 2);
    }

    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_server() {
        let ok = fake(|| Answer::Status(200, br#"{"jsonrpc":"2.0","id":1,"result":{}}"#.to_vec()));
        let mut out = Vec::new();
        let input = b"\xff\xfe\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
        serve(&ok, "t", &mut input.as_slice(), &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(
            out.contains("-32700") && out.contains("\"result\""),
            "{out}"
        );
    }

    #[test]
    fn failures_become_json_rpc_errors_with_the_request_id() {
        let down = fake(|| Answer::Unreachable("connection refused".into()));
        let r = forward(
            &down,
            "t",
            r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["id"], "a");
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not reachable")
        );

        let denied = fake(|| Answer::Status(401, b"needs Authorization: Bearer\n".to_vec()));
        let r = forward(
            &denied,
            "t",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .unwrap();
        assert!(
            r.contains("Captain answered 401: needs Authorization"),
            "{r}"
        );

        let garbage = forward(&denied, "t", "{nope").unwrap();
        assert!(garbage.contains("-32700"));
    }
}
