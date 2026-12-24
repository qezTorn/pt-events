use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, Request, StatusCode, header},
    routing::get,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use pt_events::{
    config::AppConfig,
    crypto::KeyCipher,
    db,
    domain::webhooks::WebhookDispatcher,
    sync::SyncCoordinator,
    torn::TornClient,
    web::{AppState, build_router},
};

#[derive(Clone, Default)]
struct MockTornState {
    recorded_log_queries: Arc<Mutex<Vec<(String, HashMap<String, String>)>>>,
}

async fn spawn_mock_torn_api() -> (String, MockTornState) {
    let mock_state = MockTornState::default();

    let app = Router::new()
        .route(
            "/v2/key/info",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth.ends_with("ADMINKEY12345678") {
                    Json(json!({
                        "info": {
                            "access": { "level": 1, "type": "Custom" },
                            "user": { "id": 100, "faction_id": 500 },
                            "selections": { "user": ["basic"], "faction": [], "torn": [] }
                        }
                    }))
                } else if auth.ends_with("CUSTOMLOGKEY1234") {
                    Json(json!({
                        "info": {
                            "access": { "level": 4, "type": "Custom" },
                            "user": { "id": 100, "faction_id": 500 },
                            "selections": { "user": ["basic", "log"], "faction": [], "torn": [] }
                        }
                    }))
                } else if auth.ends_with("FULLACCESSKEY123") {
                    Json(json!({
                        "info": {
                            "access": { "level": 4, "type": "Full Access" },
                            "user": { "id": 100, "faction_id": 500 },
                            "selections": { "user": ["basic", "log", "money"], "faction": [], "torn": [] }
                        }
                    }))
                } else if auth.ends_with("OUTSIDERKEY12345") {
                    Json(json!({
                        "info": {
                            "access": { "level": 1, "type": "Public Only" },
                            "user": { "id": 999, "faction_id": 99999 },
                            "selections": { "user": ["basic"], "faction": [], "torn": [] }
                        }
                    }))
                } else {
                    Json(json!({ "error": { "code": 2, "error": "Incorrect Key" } }))
                }
            }),
        )
        .route(
            "/v2/user/basic",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth.ends_with("OUTSIDERKEY12345") {
                    Json(json!({
                        "profile": { "id": 999, "name": "Outsider" },
                        "faction": { "id": 99999, "name": "Rival Faction" }
                    }))
                } else {
                    Json(json!({
                        "profile": { "id": 100, "name": "PTAdmin" },
                        "faction": { "id": 500, "name": "PT Main" }
                    }))
                }
            }),
        )
        .route(
            "/v2/user/log",
            get(
                |State(st): State<MockTornState>,
                 headers: HeaderMap,
                 Query(params): Query<HashMap<String, String>>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    st.recorded_log_queries
                        .lock()
                        .unwrap()
                        .push((auth, params.clone()));

                    let log_param = params.get("log").cloned().unwrap_or_default();
                    let now = chrono::Utc::now().timestamp();
                    if log_param.contains("4103") {
                        Json(json!({
                            "log": [
                                {
                                    "id": "torn-item-send-uuid-1",
                                    "timestamp": now,
                                    "details": { "id": 4103, "title": "Item send", "category": "Items" },
                                    "data": { "receiver": 100, "items": [{ "id": 206, "qty": 3 }] }
                                }
                            ]
                        }))
                    } else {
                        Json(json!({
                            "log": [
                                {
                                    "id": "xan-log-1",
                                    "timestamp": now,
                                    "details": { "id": 2290, "title": "Item use", "category": "Drugs" },
                                    "data": { "items": [{ "id": 206, "qty": 1 }] }
                                },
                                {
                                    "id": "xan-log-2",
                                    "timestamp": now + 1,
                                    "details": { "id": 2290, "title": "Item use", "category": "Drugs" },
                                    "data": { "items": [{ "id": 206, "qty": 1 }] }
                                }
                            ],
                            "_metadata": { "nanostamp": "1700000000000000000" }
                        }))
                    }
                },
            ),
        )
        .with_state(mock_state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}"), mock_state)
}

async fn test_app(torn_base: String) -> (Router, AppState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = AppConfig::default();
    cfg.server.uploads_dir = tmp.path().to_path_buf();
    cfg.server.behind_https_proxy = true;
    cfg.security.master_key_hex =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into();
    cfg.bootstrap.admin_torn_ids = vec![100];
    cfg.bootstrap.allowed_faction_ids = vec![500, 501];
    cfg.torn_api.api_base_url = torn_base;
    cfg.torn_api.manual_sync_cooldown_secs = 0;

    let pool = db::init_memory_pool().await.unwrap();
    db::apply_bootstrap(&pool, &cfg).await.unwrap();

    let cipher = KeyCipher::new(cfg.master_key_bytes().unwrap());
    let torn = TornClient::from_config(&cfg).unwrap();
    let webhooks = WebhookDispatcher::new(cfg.branding.app_name.clone(), "http://localhost".into());
    let sync = SyncCoordinator::new(
        pool.clone(),
        torn.clone(),
        cipher.clone(),
        webhooks.clone(),
        cfg.clone(),
    );

    let state = AppState {
        pool,
        cfg,
        torn,
        cipher,
        webhooks,
        sync,
    };
    let router = build_router(state.clone());
    (router, state, tmp)
}

async fn body_string(resp: axum::response::Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
}

#[tokio::test]
async fn end_to_end_compliance_sync_battleship_and_payouts() {
    let (mock_url, mock_state) = spawn_mock_torn_api().await;
    let (app, state, _tmp) = test_app(mock_url).await;

    // 1. Public health, ToS page, and embedded static assets return 200
    for uri in ["/health", "/tos", "/static/css/app.css", "/static/js/htmx.min.js", "/static/js/alpine.min.js"] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "Expected 200 for {uri}");
    }

    // 2. Outsider from non-allowed faction is rejected at login
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("api_key=OUTSIDERKEY12345"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("allowlist"), "Outsider should see allowlist denial");

    // 3. PT Admin signs in -> gets HttpOnly Secure cookie, ZERO login keys persisted
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("api_key=ADMINKEY12345678"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("Secure"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    let stored_keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM event_api_keys")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(stored_keys, 0, "Login key must NEVER be stored");

    // 4. Create a Battleship event, add a tile, add 2 teams, assign PTAdmin as Captain
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/manage/events/new")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "title=PT+Battleship&mode=battleship&team_mode=custom&fog_of_war=1&budget_cash=50000000&battleship_grid_size=8&battleship_fleet_csv=3,2",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    // Add a repeatable Xanax task (+2 Ammo per 2 Xanax)
    let rule_json = serde_json::to_string(&json!({
        "combinator": "all",
        "subgoals": [{
            "label": "Use 2 Xanax",
            "log_type_ids": [2290],
            "aggregation": "count",
            "target": 2.0,
            "per_member_target": 1.0,
            "filters": [{ "field": "item", "op": "eq", "value": "206" }]
        }]
    }))
    .unwrap();
    let tile_body = format!(
        "row_idx=0&col_idx=0&title=Pop+Xanax&points=10&ammo_reward=2&repeatable=1&verification_mode=hybrid&rule_json={}",
        urlencoding::encode(&rule_json)
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/tiles")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(tile_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    // Create Team Alpha & Team Bravo
    for (name, color) in [("Alpha", "%2338bdf8"), ("Bravo", "%23f43f5e")] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/events/pt-battleship/teams")
                    .header(header::COOKIE, &cookie_pair)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("name={name}&color={color}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    }

    let alpha_id: i64 = sqlx::query_scalar("SELECT id FROM teams WHERE name = 'Alpha'")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    let bravo_id: i64 = sqlx::query_scalar("SELECT id FROM teams WHERE name = 'Bravo'")
        .fetch_one(&state.pool)
        .await
        .unwrap();

    // Assign PTAdmin (100) as Captain of Alpha
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/teams/assign")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("team_id={alpha_id}&torn_id=100&team_role=captain&payout_faction_id=500")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    // Move event to Live -> auto-places Battleship fleets for both teams!
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/lifecycle")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("next_status=live"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let ship_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM battleship_ships")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(ship_count, 4, "2 ships × 2 teams should be auto-placed on Live transition");

    // 5. Strict key compliance: Full Access key without consent is REJECTED
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/opt-in-key")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("api_key=FULLACCESSKEY123&accept_tos=1"))
                .unwrap(),
        )
        .await
        .unwrap();
    let loc = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(loc.contains("err="), "Full Access key without explicit consent must be rejected");

    // Least-privilege Custom key succeeds & is encrypted at rest
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/opt-in-key")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("api_key=CUSTOMLOGKEY1234&accept_tos=1"))
                .unwrap(),
        )
        .await
        .unwrap();
    let loc = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(loc.contains("msg="), "Custom user:basic,log key should be accepted");

    // 6. Trigger live sync ("Sync My Team") -> polls strictly filtered `log=2290&comment=PTEvents`, awards +2 Ammo!
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/sync")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("scope=team"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sync_html = body_string(resp).await;
    assert!(sync_html.contains("Syncing") || sync_html.contains("Sync Complete"));

    // Wait briefly for background sync task to complete against local mock Torn API
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let recorded = mock_state.recorded_log_queries.lock().unwrap().clone();
    assert!(!recorded.is_empty(), "Expected filtered v2/user/log request");
    let (auth_hdr, params) = &recorded[0];
    assert_eq!(auth_hdr, "ApiKey CUSTOMLOGKEY1234");
    assert_eq!(params.get("log").map(String::as_str), Some("2290"));
    assert_eq!(params.get("comment").map(String::as_str), Some("PTEvents"));
    assert!(!params.contains_key("key"), "API key must NEVER be passed in URL query string");

    let ammo_earned: i64 = sqlx::query_scalar("SELECT ammo_earned FROM teams WHERE id = ?")
        .bind(alpha_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(ammo_earned, 2, "2 Xanax logs should complete tile and grant 2 Ammo");

    // 7. Captain fires 1 shot at Bravo (0,0) -> decrements ammo_spent to 1
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/fire")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("target_team_id={bravo_id}&row_idx=0&col_idx=0")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let ammo_spent: i64 = sqlx::query_scalar("SELECT ammo_spent FROM teams WHERE id = ?")
        .bind(alpha_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(ammo_spent, 1);

    // 8. Payouts: allocate cash + item, verify item against mock Torn log, export per-faction HQ CSV
    let _ = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/payouts")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("scope=team_split&asset_type=cash&team_id={alpha_id}&cash_amount=15000000&reason=Winner")))
                .unwrap(),
        )
        .await
        .unwrap();

    let _ = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/payouts")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("scope=individual&asset_type=item&recipient_torn_id=100&item_id=206&item_qty=3&reason=MVP+Xanax"))
                .unwrap(),
        )
        .await
        .unwrap();

    // Auto-verify item payout via on-demand staff key
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/payouts/verify-items")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("staff_api_key=CUSTOMLOGKEY1234"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let verified_items: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM payouts WHERE asset_type = 'item' AND status = 'verified' AND payment_ref = 'torn-item-send-uuid-1'",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(verified_items, 1, "Item payout should be auto-verified with Torn log UUID");

    // Export HQ CSV filtered by faction 500
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/events/pt-battleship/payouts/export-hq.csv?faction_id=500")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let csv = body_string(resp).await;
    assert!(csv.contains("15000000") && csv.contains("PTAdmin"));

    // 9. Archive event -> AUTOMATICALLY PURGES ALL STORED EVENT API KEYS!
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/pt-battleship/lifecycle")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("next_status=archived"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let remaining_keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM event_api_keys")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(remaining_keys, 0, "Archiving event MUST purge all stored event API keys");

    let _: Value = json!({"verified": true});
}
