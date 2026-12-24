use crate::AppState;
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Append-only JSONL audit: who (ip), what (method/path/query), how it went
/// (status), how long it took (ms). A request-audit log without the
/// machinery — traffic here is tiny, single-user.
pub struct Audit {
    file: Mutex<std::fs::File>,
}

impl Audit {
    pub fn open(path: &Path) -> anyhow::Result<Audit> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        Ok(Audit {
            file: Mutex::new(file),
        })
    }

    /// One write per record: `writeln!` on a File issues a write per formatted
    /// piece, and a reader arriving in between saw a record cut into fragments.
    fn append(&self, line: &serde_json::Value) {
        if let Ok(mut f) = self.file.lock() {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }
}

pub async fn audit_mw(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let method = req.method().to_string();

    // Skip polling & internal dashboard noise:
    // - healthz probe
    // - audit & activity log polling
    // - tag taxonomy fetching (/tags)
    // - background lists without filter (/incidents, /tasks with GET)
    // - empty search polling (/search without q parameter)
    let is_polling = path == "/healthz"
        || path == "/api/audit"
        || path == "/api/activity"
        || path == "/tags"
        || ((path == "/incidents" || path == "/tasks" || path == "/deadlines") && method == "GET")
        || (path == "/search" && !query.contains("q="));

    if is_polling {
        return next.run(req).await;
    }

    let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| "-".into());
    let start = std::time::Instant::now();
    let resp = next.run(req).await;
    let ms = start.elapsed().as_millis() as u64;
    let (resp, written) = if method == "GET" {
        (resp, None)
    } else {
        written(resp).await
    };
    let mut line = serde_json::json!({
        "ts": ts,
        "ip": ip,
        "method": method,
        "path": path,
        "query": query,
        "status": resp.status().as_u16(),
        "ms": ms,
        "actor": resp.extensions().get::<crate::auth::ActorTag>().map(|t| t.0.clone()).unwrap_or_else(|| "-".into()),
        "by": resp.extensions().get::<crate::auth::ByTag>().and_then(|t| t.0.clone()),
    });
    if let Some((key, sha)) = written {
        line["key"] = key.into();
        if let Some(sha) = sha {
            line["sha"] = sha.into();
        }
    }
    st.audit.append(&line);
    resp
}

/// Largest write answer read back for the audit line; the write routes answer
/// with a few hundred bytes, and anything larger passes through untouched.
const WRITTEN_MAX: u64 = 64 * 1024;

/// Which entry a write changed and the commit that holds it, read from the
/// answer: `POST /knowledge`, `/incidents` and `/tasks` carry the key in the
/// body, so method and path alone do not say which entry changed. Of an unchanged
/// write only the key is kept: the sha in its answer is a version written before.
/// A refused one has neither.
async fn written(resp: Response) -> (Response, Option<(String, Option<String>)>) {
    use axum::body::{Body, HttpBody};
    let json = resp
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    let small = resp
        .body()
        .size_hint()
        .exact()
        .is_some_and(|n| n <= WRITTEN_MAX);
    if !resp.status().is_success() || !json || !small {
        return (resp, None);
    }
    let (parts, body) = resp.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, WRITTEN_MAX as usize).await else {
        // the answer is gone: say so with a 500 rather than send a 2xx whose
        // headers promise a body it no longer has; the extensions stay, so the
        // line still names the actor
        let mut parts = parts;
        parts.status = axum::http::StatusCode::INTERNAL_SERVER_ERROR;
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        parts.headers.remove(axum::http::header::CONTENT_TYPE);
        return (Response::from_parts(parts, Body::empty()), None);
    };
    let got = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| {
            let key = v.get("key")?.as_str()?.to_string();
            Some((
                key,
                v.get("sha").filter(|_| v["changed"] != false).and_then(|s| s.as_str()).map(str::to_string),
            ))
        });
    (Response::from_parts(parts, Body::from(bytes)), got)
}
