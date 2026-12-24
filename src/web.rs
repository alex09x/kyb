/*
 * KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

use crate::AppState;
use axum::extract::{Query, State};
use axum::http::header;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

// Assembled by build.rs from src/web/{index.html,css/*,js/*}.
pub const UI_HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/index.html"));

pub async fn serve_ui() -> impl IntoResponse {
    // The page is the one built into the binary. A file can stand in for it only when
    // KYB_UI_PATH names it: a development convenience, never something a stray file on
    // the data volume can trigger (a forgotten /data/index.html once kept an old console
    // alive across an image roll).
    let content = match std::env::var("KYB_UI_PATH") {
        Ok(path) => std::fs::read_to_string(&path).unwrap_or_else(|_| UI_HTML.to_string()),
        Err(_) => UI_HTML.to_string(),
    };
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache, no-store, must-revalidate"),
        ],
        content,
    )
}

#[derive(Deserialize, Default)]
pub struct AuditQ {
    pub limit: Option<usize>,
}

pub async fn api_audit(State(st): State<Arc<AppState>>, Query(q): Query<AuditQ>) -> Response {
    let limit = q.limit.unwrap_or(50).min(200);
    let entries = std::fs::read_to_string(&st.audit_path).map(|t| audit_entries(&t, limit)).unwrap_or_default();

    (
        StatusCode::OK,
        Json(json!({
            "count": entries.len(),
            "entries": entries,
        })),
    )
        .into_response()
}

pub async fn api_activity(State(st): State<Arc<AppState>>) -> Response {
    let entries = st.store.recent_commits(60).unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({
            "count": entries.len(),
            "activity": entries,
        })),
    )
        .into_response()
}

/// The newest `limit` records of the audit log, newest first.
///
/// The log is appended to while it is read. A line without its newline is still
/// being written, so it is left out; and only objects count - a fragment of a
/// line (`200`, `"status"`) is valid JSON, and a console that took it for a
/// record broke on it.
fn audit_entries(text: &str, limit: usize) -> Vec<Value> {
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    complete
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok().filter(Value::is_object))
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use axum::body::Body;
    use axum::http::Request;
    use std::io::Write;
    use tower::ServiceExt;

    #[test]
    fn test_ui_html_structure_and_integrity() {
        assert!(!UI_HTML.is_empty(), "UI HTML must not be empty");
        assert!(UI_HTML.starts_with("<!DOCTYPE html>"), "Must declare html5 doctype");
        assert!(UI_HTML.contains("<title>KYB — Fleet Memory & Control Room</title>"));

        // All 5 core tabs present
        assert!(UI_HTML.contains(r#"id="tab-search""#));
        assert!(UI_HTML.contains(r#"id="tab-incidents""#));
        assert!(UI_HTML.contains(r#"id="tab-tasks""#));
        assert!(UI_HTML.contains(r#"id="tab-services""#));
        assert!(UI_HTML.contains(r#"id="tab-feed""#));

        // Modals present
        assert!(UI_HTML.contains(r#"id="newModal""#));
        assert!(UI_HTML.contains(r#"id="editModal""#));
        assert!(UI_HTML.contains(r#"id="resolveIncidentModal""#));
        assert!(UI_HTML.contains(r#"id="resolveTaskModal""#));
        assert!(UI_HTML.contains(r#"id="shortcutsModal""#));
        assert!(UI_HTML.contains(r#"id="toastContainer""#));

        // Interactive controls and inputs present
        assert!(UI_HTML.contains(r#"id="globalSearch""#));
        assert!(UI_HTML.contains(r#"id="sortSelect""#));
        assert!(UI_HTML.contains(r#"id="placesList""#));
        assert!(UI_HTML.contains(r#"id="placeDetail""#));
        // the attention queues and the change ledger
        assert!(UI_HTML.contains(r#"id="incQueue""#));
        assert!(UI_HTML.contains(r#"id="incidentRows""#));
        assert!(UI_HTML.contains(r#"id="taskQueue""#));
        assert!(UI_HTML.contains(r#"id="taskRows""#));
        assert!(UI_HTML.contains(r#"id="ledBody""#));
        assert!(UI_HTML.contains(r#"id="blockTaskModal""#));

        // Scripts and essential functions
        assert_eq!(UI_HTML.matches("<script>").count(), 1);
        assert_eq!(UI_HTML.matches("</script>").count(), 1);
        assert_eq!(UI_HTML.matches("<style>").count(), 1);
        assert_eq!(UI_HTML.matches("</style>").count(), 1);

        let required_fns = [
            "function renderMarkdown",
            "function timeAgo",
            "function refreshAll",
            "function renderHeaderStats",
            "function renderKnowledgeList",
            "function selectEntry",
            "function inspectRevision",
            "function renderVersions",
            "function renderIncidents",
            "function filterIncidents",
            "function filterIncidentsSeverity",
            "function renderTasks",
            "function transitionTask",
            "function submitResolveIncident",
            "function submitResolveTask",
            "function renderFeed",
            "function renderPlaces",
            "function renderPlaceDetail",
            "function relatedHtml",
            "function loadWhoami",
            "function submitToken",
            "function switchTab",
            "function openNewModal",
            "function submitNewModal",
            "function openEditModal",
            "function submitEditModal",
            "function openShortcutsModal",
            "function jsArg",
        ];

        for f in required_fns {
            assert!(UI_HTML.contains(f), "Missing essential JS function: {}", f);
        }
    }

    #[tokio::test]
    async fn test_serve_ui_headers() {
        let resp = serve_ui().await.into_response();
        assert_eq!(resp.status(), StatusCode::OK);

        let ctype = resp.headers().get(header::CONTENT_TYPE).unwrap();
        assert_eq!(ctype, "text/html; charset=utf-8");

        let cache = resp.headers().get(header::CACHE_CONTROL).unwrap();
        assert_eq!(cache, "no-cache, no-store, must-revalidate");

        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let body_str = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(body_str, UI_HTML);
    }

    fn test_setup() -> (axum::Router, tempfile::TempDir, tempfile::TempDir, std::path::PathBuf) {
        let data = tempfile::tempdir().unwrap();
        let idx = tempfile::tempdir().unwrap();
        let audit_path = idx.path().join("audit.jsonl");
        let cfg = crate::config::Config {
            data_dir: data.path().to_path_buf(),
            index_dir: idx.path().to_path_buf(),
            audit_path: audit_path.clone(),
            model_dir: idx.path().join("no-model"),
            multilingual_dir: None,
            addr: String::new(),
        };
        // the tests must not depend on what KYB_AUTH happens to be in the environment
        let state = crate::build_state_with(&cfg, crate::auth::Auth::off()).unwrap();
        (crate::build_app(state), data, idx, audit_path)
    }

    #[tokio::test]
    async fn test_api_audit_empty_file() {
        let (app, _data, _idx, _audit_path) = test_setup();

        let req = Request::builder()
            .method("GET")
            .uri("/api/audit")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["count"], 0);
        assert_eq!(val["entries"], json!([]));
    }

    #[test]
    fn audit_skips_fragments_and_the_line_still_being_written() {
        // what a reader saw while a record was appended piece by piece
        let text = "{\"path\":\"/a\"}\n200\n\"status\"\n{\"path\":\"/b\"}\n{\"path\":\"/c\",\"st";
        let got = audit_entries(text, 10);
        assert_eq!(got, vec![json!({"path": "/b"}), json!({"path": "/a"})], "newest first, objects only");
        assert_eq!(audit_entries(text, 1), vec![json!({"path": "/b"})]);
        assert!(audit_entries("{\"path\":\"/only-partial\"}", 10).is_empty(), "no newline yet: still being written");
    }

    #[tokio::test]
    async fn test_api_audit_ordering_and_limit() {
        let (app, _data, _idx, audit_path) = test_setup();

        // Write 5 entries
        {
            let mut f = File::create(&audit_path).unwrap();
            for i in 1..=5 {
                let line = json!({
                    "ts": format!("2026-09-29T12:00:0{}Z", i),
                    "method": "GET",
                    "path": format!("/test/{}", i),
                    "status": 200,
                    "ms": i,
                    "ip": "127.0.0.1"
                });
                writeln!(f, "{}", line).unwrap();
            }
        }

        // Query with limit=3
        let req = Request::builder()
            .method("GET")
            .uri("/api/audit?limit=3")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["count"], 3);
        let entries = val["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);

        // Newest lines first
        assert_eq!(entries[0]["path"], "/test/5");
        assert_eq!(entries[1]["path"], "/test/4");
        assert_eq!(entries[2]["path"], "/test/3");
    }

    #[tokio::test]
    async fn test_router_serves_root_ui() {
        let (app, _data, _idx, _audit_path) = test_setup();

        let req = Request::builder()
            .method("GET")
            .uri("/")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let ctype = resp.headers().get(header::CONTENT_TYPE).unwrap();
        assert_eq!(ctype, "text/html; charset=utf-8");

        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("KYB — Fleet Memory & Control Room"));
    }

    #[tokio::test]
    async fn test_api_activity_returns_list() {
        let (app, _data, _idx, _audit_path) = test_setup();

        let req = Request::builder()
            .method("GET")
            .uri("/api/activity")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(val.get("count").is_some());
        assert!(val.get("activity").is_some());
    }
}
