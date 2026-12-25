//! A sign-in that ends, and one that changes while the old one is being refreshed.

use captain_core::{Ask, AskState};

use super::*;
use crate::testkit::Harness;

/// What a misbehaving server answers a refresh; the slow ones leave time to sign in again.
pub(super) async fn refresh_answer(quirk: &str) -> Response {
    if quirk.starts_with("slow") {
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    match quirk {
        "slow" => {
            j(json!({ "access_token": "old-account", "refresh_token": "old-rt" })).into_response()
        }
        "down" => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            r#"{"error":"invalid_grant","error_description":"Refresh token expired"}"#,
        )
            .into_response(),
    }
}

fn quirk(t: &T, q: &str) {
    *t.remote.oauth_quirk.lock().unwrap() = q.into();
}

async fn with_cards() -> (T, Harness) {
    let (t, h) = (setup().await, Harness::new(false).await);
    t.svc.plug_cards(Arc::clone(&h.store));
    sign_in(&t).await;
    t.clock.advance(3_600_000);
    (t, h)
}

fn cards(h: &Harness, state: AskState) -> Vec<Ask> {
    let p = captain_core::AskListParams {
        state: Some(state),
        ..Default::default()
    };
    h.store.query(|c| c.ask_list(&p)).unwrap().items
}

#[tokio::test]
async fn an_ended_sign_in_is_one_card_until_the_person_signs_in() {
    let (t, h) = with_cards().await;
    quirk(&t, "ended");
    for _ in 0..3 {
        let e = t.svc.access_token("atl", None).await.unwrap_err();
        assert!(
            e.contains("sign in again (capi connector login atl)"),
            "{e}"
        );
    }
    let open = cards(&h, AskState::Open);
    assert_eq!(open.len(), 1);
    assert!(open[0].body.contains("capi connector login atl"));
    assert_eq!(open[0].route_to, "user");
    let shown = first(&t);
    assert_eq!(shown.state, "error");
    assert!(shown.last_error.unwrap().contains("sign in again"));

    quirk(&t, "");
    // Only opening the sign-in page is not signing in: it said "connected" at once (12/23).
    t.svc.login("atl").await.unwrap();
    assert_eq!(first(&t).state, "error");
    assert_eq!(sign_in_again(&t).await.status, 200);
    assert!(cards(&h, AskState::Open).is_empty());
    assert_eq!(first(&t).state, "connected");
}

#[tokio::test]
async fn a_card_the_person_closed_stays_closed() {
    let (t, h) = with_cards().await;
    quirk(&t, "ended");
    t.svc.access_token("atl", None).await.unwrap_err();
    let p = captain_core::domains::asks::DismissParams {
        id: cards(&h, AskState::Open)[0].id.clone(),
        reason: None,
    };
    h.store
        .command_as("user", |c, ctx| c.ask_dismiss(ctx, &p))
        .unwrap();
    t.svc.access_token("atl", None).await.unwrap_err();
    assert!(cards(&h, AskState::Open).is_empty());
}

#[tokio::test]
async fn a_server_that_is_down_asks_nobody() {
    let (t, h) = with_cards().await;
    quirk(&t, "down");
    t.svc.access_token("atl", None).await.unwrap_err();
    assert!(cards(&h, AskState::Open).is_empty());
    quirk(&t, "");
    t.svc.access_token("atl", None).await.unwrap();
    assert_eq!(first(&t).last_error, None);
}

#[tokio::test]
async fn removing_the_connector_closes_its_card() {
    let (t, h) = with_cards().await;
    quirk(&t, "ended");
    t.svc.access_token("atl", None).await.unwrap_err();
    t.svc.remove("atl").unwrap();
    assert!(cards(&h, AskState::Open).is_empty());
}

#[tokio::test]
async fn a_new_sign_in_wins_over_a_refresh_of_the_old_one() {
    for q in ["slow", "slow-ended"] {
        let (t, h) = with_cards().await;
        quirk(&t, q);
        let (used, page) = tokio::join!(t.svc.access_token("atl", None), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            sign_in_again(&t).await
        });
        assert_eq!(page.status, 200);
        // The call that waited goes on as the new account.
        assert_eq!(used.unwrap(), "at-2", "{q}");
        assert_eq!(t.svc.access_token("atl", None).await.unwrap(), "at-2");
        assert_eq!(first(&t).state, "connected", "{q}");
        assert!(cards(&h, AskState::Open).is_empty(), "{q}");
    }
}

#[tokio::test]
async fn a_refresh_does_not_bring_back_a_removed_connectors_tokens() {
    let (t, _h) = with_cards().await;
    quirk(&t, "slow");
    let (used, ()) = tokio::join!(t.svc.access_token("atl", None), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        t.svc.remove("atl").unwrap();
    });
    used.unwrap_err();
    assert!(!t.home.join("secrets/connectors/atl.json").exists());
}

#[tokio::test]
async fn a_server_that_never_answers_or_never_ends_does_not_hold_the_sign_in() {
    let t = setup().await;
    let silent = Router::new().fallback(std::future::pending::<Response>);
    let endless = Router::new().fallback(|| async {
        let body = futures_util::stream::repeat_with(|| {
            Ok::<_, std::io::Error>(Bytes::from_static(b"not enabled "))
        });
        (StatusCode::FORBIDDEN, Body::from_stream(body)).into_response()
    });
    let mut said = Vec::new();
    // The second one is given up long before its time is over.
    for (router, patience) in [(silent, 1), (endless, 60)] {
        let url = format!("http://127.0.0.1:{}/mcp", serve(router).await);
        let first = t.svc.handshake(&url, "at", Duration::from_secs(patience));
        let answer = tokio::time::timeout(Duration::from_secs(20), first).await;
        said.push(answer.unwrap().unwrap());
    }
    assert!(said[0].ends_with("no answer in 1 s"), "{said:?}");
    assert!(said[1].contains("(HTTP 403): not enabled"), "{said:?}");
    assert!(said[1].len() < 500);
}

/// Sends `req` and hangs up before the answer, as an agent that is stopped or a closed tab does.
async fn hang_up(req: reqwest::RequestBuilder, t: &T) {
    let before = t.remote.calls("/as/token").len();
    let call = tokio::spawn(req.send());
    while t.remote.calls("/as/token").len() == before {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    call.abort();
    let _ = call.await;
    // The web server notices, and drops the request.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

// The server had spent the old refresh token and the new one was dropped with the request: the
// person was asked to sign in again after stopping an agent (exploratory test 12/25).
#[tokio::test]
async fn an_agent_that_hangs_up_during_a_refresh_costs_no_sign_in() {
    let (t, _h) = with_cards().await;
    let port = proxy_port(&t).await;
    quirk(&t, "slow");
    let call = http()
        .post(format!("http://127.0.0.1:{port}/mcp/atl"))
        .header("authorization", "Bearer tok-captain")
        .body(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    hang_up(call, &t).await;
    // A daemon that stops right then waits for it too.
    Arc::clone(&t.svc).stop().await;
    let kept = t.svc.read_secret("atl").unwrap();
    assert_eq!(kept.refresh_token.as_deref(), Some("old-rt"));
}

#[tokio::test]
async fn a_tab_closed_during_the_sign_in_still_signs_in() {
    let t = setup().await;
    add(&t, "atl");
    let port = proxy_port(&t).await;
    let login = t.svc.login("atl").await.unwrap();
    let state = query(&login.authorize_url)["state"].clone();
    quirk(&t, "slow-code");
    let url = format!("http://127.0.0.1:{port}/oauth/callback?state={state}&code=c");
    hang_up(http().get(url), &t).await;
    Arc::clone(&t.svc).stop().await;
    let kept = t.svc.read_secret("atl").unwrap();
    assert_eq!(kept.refresh_token.as_deref(), Some("rt-1"));
}
