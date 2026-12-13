//! HTTP REST API, SSE event stream, and Streamable HTTP MCP endpoint.
//! Listens on `127.0.0.1:<api_port>` with live port hot-reload and constant-time Bearer auth.

use super::AppBackend;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use mynote_core::{
    CreateNoteInput, Note, SearchFilter, UpdateNoteInput, VaultEvent, handle_mcp_payload,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

const ENCRYPTED_API_NOTICE: &str =
    "[已加密笔记] 正文已在本地加密保护，请通过 MyNote 桌面端输入密码解锁查看或修改。";

fn sanitize_note(mut n: Note) -> Note {
    if n.encrypted {
        n.body = ENCRYPTED_API_NOTICE.to_string();
    }
    n
}

/// Constant-time byte slice equality to prevent timing attacks on the Bearer token.
fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn spawn_api_server(state: Arc<AppBackend>) {
    // Zero is a disabled sentinel. Never pass it to bind (which would open a random port).
    let init_port = state
        .config
        .read()
        .map(|c| if c.api_enabled { c.api_port } else { 0 })
        .unwrap_or(0);
    let (port_tx, mut port_rx) = tokio::sync::watch::channel(init_port);
    *state.api_port_tx.lock().unwrap() = Some(port_tx);

    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(_) => return,
        };
        rt.block_on(async move {
            loop {
                let port = *port_rx.borrow_and_update();
                if port == 0 {
                    if port_rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                }
                let app = build_router(state.clone());
                let addr = SocketAddr::from(([127, 0, 0, 1], port));

                match tokio::net::TcpListener::bind(addr).await {
                    Ok(listener) => {
                        if let Ok(mut err_slot) = state.api_bind_error.write() {
                            *err_slot = None;
                        }
                        let mut shutdown_rx = port_rx.clone();
                        let _ = axum::serve(listener, app)
                            .with_graceful_shutdown(async move {
                                let _ = shutdown_rx.changed().await;
                            })
                            .await;
                    }
                    Err(e) => {
                        if let Ok(mut err_slot) = state.api_bind_error.write() {
                            *err_slot = Some(format!("端口 {} 绑定失败：{}", port, e));
                        }
                        // Wait until user changes port
                        if port_rx.changed().await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
    });
}

fn build_router(state: Arc<AppBackend>) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/notes", get(list_notes).post(create_note))
        .route(
            "/v1/notes/{id}",
            get(get_note).patch(update_note).delete(delete_note),
        )
        .route("/v1/trash", get(list_trash))
        .route("/v1/trash/{id}/restore", post(restore_trash_note))
        .route(
            "/v1/folders",
            get(list_folders)
                .post(create_folder)
                .patch(rename_folder)
                .delete(delete_folder),
        )
        .route(
            "/v1/tags",
            get(list_tags).patch(rename_tag).delete(delete_tag),
        )
        .route("/v1/events", get(sse_events))
        .route("/mcp", post(mcp_endpoint).delete(mcp_delete))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

async fn cors_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(resp.headers_mut());
        return resp;
    }
    let mut resp = next.run(req).await;
    apply_cors_headers(resp.headers_mut());
    resp
}

fn apply_cors_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type, Accept, Mcp-Session-Id"),
    );
}

fn check_auth(
    state: &AppBackend,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<(), (StatusCode, &'static str)> {
    if state.vault.read().unwrap().locked() {
        return Err((StatusCode::LOCKED, "VAULT_LOCKED"));
    }
    let cfg = state
        .config
        .read()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Internal config error"))?;
    if !cfg.api_enabled {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "API is disabled"));
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(str::trim)
        .or(query_token);
    if let Some(tok) = bearer {
        if ct_eq(tok, &cfg.api_token) {
            return Ok(());
        }
    }
    Err((StatusCode::UNAUTHORIZED, "Unauthorized"))
}

fn auth_err_resp(
    state: &AppBackend,
    method: &str,
    path: &str,
    (code, msg): (StatusCode, &'static str),
) -> Response {
    state.record_api_log(method, path, code.as_u16());
    (code, Json(json!({ "error": msg }))).into_response()
}

async fn health(State(state): State<Arc<AppBackend>>) -> impl IntoResponse {
    let (enabled, port) = state
        .config
        .read()
        .map(|c| (c.api_enabled, c.api_port))
        .unwrap_or((false, 7878));
    Json(json!({
        "ok": true,
        "app": "MyNote",
        "engine": "gpui",
        "apiEnabled": enabled,
        "host": "127.0.0.1",
        "port": port,
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[derive(Deserialize)]
struct ListQuery {
    q: Option<String>,
    folder: Option<String>,
    tag: Option<String>,
    pinned: Option<bool>,
    source: Option<String>,
    limit: Option<usize>,
}

async fn list_notes(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> impl IntoResponse {
    let log_path = match &q.q {
        Some(qs) if !qs.is_empty() => format!("/v1/notes?q={}", qs),
        _ => "/v1/notes".into(),
    };
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", &log_path, err);
    }
    let filter = SearchFilter {
        query: q.q,
        folder: q.folder,
        tag: q.tag,
        pinned: q.pinned,
        source: q.source,
        limit: q.limit,
    };
    match state.vault.read().unwrap().list_notes(&filter) {
        Ok(notes) => {
            state.record_api_log("GET", &log_path, 200);
            (StatusCode::OK, Json(json!({ "notes": notes }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", &log_path, 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn get_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let log_path = format!("/v1/notes/{}", id);
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", &log_path, err);
    }
    match state.vault.read().unwrap().get_note(&id) {
        Ok(note) => {
            state.record_api_log("GET", &log_path, 200);
            (StatusCode::OK, Json(json!(sanitize_note(note)))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", &log_path, 404);
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ApiCreateNote {
    title: Option<String>,
    body: Option<String>,
    content: Option<String>,
    folder: Option<String>,
    pinned: Option<bool>,
    tags: Option<Vec<String>>,
}

async fn create_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(p): Json<ApiCreateNote>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", "/v1/notes", err);
    }
    let input = CreateNoteInput {
        title: p.title,
        body: p.body.or(p.content),
        folder: p.folder,
        pinned: p.pinned,
        source: Some("api".into()),
        tags: p.tags,
    };
    match state.vault.read().unwrap().create_note(input) {
        Ok(note) => {
            state.record_api_log("POST", "/v1/notes", 201);
            state.emit_event(VaultEvent {
                kind: "created".into(),
                note_id: Some(note.id.clone()),
                title: Some(note.title.clone()),
                source: Some("api".into()),
            });
            (StatusCode::CREATED, Json(json!(note))).into_response()
        }
        Err(e) => {
            state.record_api_log("POST", "/v1/notes", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ApiUpdateNote {
    title: Option<String>,
    body: Option<String>,
    content: Option<String>,
    append: Option<String>,
    folder: Option<String>,
    pinned: Option<bool>,
    tags: Option<Vec<String>>,
}

async fn update_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(p): Json<ApiUpdateNote>,
) -> impl IntoResponse {
    let log_path = format!("/v1/notes/{}", id);
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "PATCH", &log_path, err);
    }
    let input = UpdateNoteInput {
        title: p.title,
        body: p.body.or(p.content),
        append: p.append,
        folder: p.folder,
        pinned: p.pinned,
        tags: p.tags,
    };
    match state.vault.read().unwrap().update_note(&id, input) {
        Ok(note) => {
            state.record_api_log("PATCH", &log_path, 200);
            state.emit_event(VaultEvent {
                kind: "updated".into(),
                note_id: Some(note.id.clone()),
                title: Some(note.title.clone()),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!(sanitize_note(note)))).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            let code = if msg.contains("已加密") {
                StatusCode::FORBIDDEN
            } else if msg.contains("not found") || msg.contains("Not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            state.record_api_log("PATCH", &log_path, code.as_u16());
            (code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

async fn delete_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let log_path = format!("/v1/notes/{}", id);
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "DELETE", &log_path, err);
    }
    match state.vault.read().unwrap().delete_note(&id) {
        Ok(note) => {
            state.record_api_log("DELETE", &log_path, 200);
            state.emit_event(VaultEvent {
                kind: "deleted".into(),
                note_id: Some(note.id.clone()),
                title: Some(note.title.clone()),
                source: Some("api".into()),
            });
            (
                StatusCode::OK,
                Json(json!({ "deleted": note.id, "inTrash": true })),
            )
                .into_response()
        }
        Err(e) => {
            state.record_api_log("DELETE", &log_path, 404);
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn list_trash(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/trash", err);
    }
    match state.vault.read().unwrap().list_trash() {
        Ok(notes) => {
            state.record_api_log("GET", "/v1/trash", 200);
            (StatusCode::OK, Json(json!({ "notes": notes }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/trash", 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn restore_trash_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let log_path = format!("/v1/trash/{}/restore", id);
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", &log_path, err);
    }
    match state.vault.read().unwrap().restore_note(&id) {
        Ok(note) => {
            state.record_api_log("POST", &log_path, 200);
            state.emit_event(VaultEvent {
                kind: "created".into(),
                note_id: Some(note.id.clone()),
                title: Some(note.title.clone()),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!(sanitize_note(note)))).into_response()
        }
        Err(e) => {
            state.record_api_log("POST", &log_path, 404);
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn list_folders(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/folders", err);
    }
    match state.vault.read().unwrap().list_folders() {
        Ok(folders) => {
            state.record_api_log("GET", "/v1/folders", 200);
            (StatusCode::OK, Json(json!({ "folders": folders }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/folders", 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct FolderCreate {
    path: String,
}

async fn create_folder(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(p): Json<FolderCreate>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", "/v1/folders", err);
    }
    match state.vault.read().unwrap().create_folder(&p.path) {
        Ok(f) => {
            state.record_api_log("POST", "/v1/folders", 201);
            state.emit_event(VaultEvent {
                kind: "folders_changed".into(),
                note_id: None,
                title: Some(f.path.clone()),
                source: Some("api".into()),
            });
            (StatusCode::CREATED, Json(json!(f))).into_response()
        }
        Err(e) => {
            state.record_api_log("POST", "/v1/folders", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderRename {
    old_path: String,
    new_path: String,
}

async fn rename_folder(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(p): Json<FolderRename>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "PATCH", "/v1/folders", err);
    }
    match state
        .vault
        .read()
        .unwrap()
        .rename_folder(&p.old_path, &p.new_path)
    {
        Ok(new_p) => {
            state.record_api_log("PATCH", "/v1/folders", 200);
            state.emit_event(VaultEvent {
                kind: "folders_changed".into(),
                note_id: None,
                title: Some(new_p.clone()),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!({ "path": new_p }))).into_response()
        }
        Err(e) => {
            state.record_api_log("PATCH", "/v1/folders", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct FolderDelQuery {
    path: String,
}

async fn delete_folder(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<FolderDelQuery>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "DELETE", "/v1/folders", err);
    }
    if q.path.trim() == "收件箱" {
        state.record_api_log("DELETE", "/v1/folders", 400);
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "无法删除默认文件夹「收件箱」" })),
        )
            .into_response();
    }
    match state.vault.read().unwrap().delete_folder(&q.path) {
        Ok(()) => {
            state.record_api_log("DELETE", "/v1/folders", 200);
            state.emit_event(VaultEvent {
                kind: "folders_changed".into(),
                note_id: None,
                title: Some(q.path),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Err(e) => {
            state.record_api_log("DELETE", "/v1/folders", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn list_tags(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/tags", err);
    }
    match state.vault.read().unwrap().list_tags() {
        Ok(tags) => {
            state.record_api_log("GET", "/v1/tags", 200);
            (StatusCode::OK, Json(json!({ "tags": tags }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/tags", 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagRename {
    old_tag: String,
    new_tag: String,
}

async fn rename_tag(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(p): Json<TagRename>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "PATCH", "/v1/tags", err);
    }
    match state
        .vault
        .read()
        .unwrap()
        .rename_tag(&p.old_tag, &p.new_tag)
    {
        Ok(updated) => {
            state.record_api_log("PATCH", "/v1/tags", 200);
            state.emit_event(VaultEvent {
                kind: "updated".into(),
                note_id: None,
                title: Some(format!("#{} -> #{}", p.old_tag, p.new_tag)),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!({ "updatedNotes": updated }))).into_response()
        }
        Err(e) => {
            state.record_api_log("PATCH", "/v1/tags", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct TagDelQuery {
    name: String,
}

async fn delete_tag(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<TagDelQuery>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "DELETE", "/v1/tags", err);
    }
    match state.vault.read().unwrap().delete_tag(&q.name) {
        Ok(updated) => {
            state.record_api_log("DELETE", "/v1/tags", 200);
            state.emit_event(VaultEvent {
                kind: "updated".into(),
                note_id: None,
                title: Some(format!("#{}", q.name)),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!({ "updatedNotes": updated }))).into_response()
        }
        Err(e) => {
            state.record_api_log("DELETE", "/v1/tags", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

async fn sse_events(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, StatusCode> {
    let rx = state.events.subscribe();
    let shutdown = state
        .api_port_tx
        .lock()
        .unwrap()
        .as_ref()
        .map(|tx| tx.subscribe());
    check_auth(&state, &headers, q.token.as_deref()).map_err(|(code, _)| code)?;
    let stream = BroadcastStream::new(rx)
        .take_while(|msg| match msg {
            Ok(ev) => ev.kind != "vault_locked" && ev.kind != "vault_changed",
            // Keep the SSE stream alive if a burst caused broadcast lag.
            Err(_) => true,
        })
        .filter_map(|msg| match msg {
            Ok(ev) => {
                let data = serde_json::to_string(&ev).unwrap_or_default();
                Some(Ok(Event::default().event(ev.kind).data(data)))
            }
            Err(_) => None,
        });
    // Do not let an open event stream keep the old listener alive during a rebind.
    let stream = futures_util::StreamExt::take_until(stream, async move {
        if let Some(mut rx) = shutdown {
            let _ = rx.changed().await;
        } else {
            std::future::pending::<()>().await
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn mcp_delete(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "DELETE", "/mcp", err);
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn mcp_endpoint(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", "/mcp", err);
    }
    let v = state.vault.read().unwrap();
    if let Some(expected) = headers.get("X-MyNote-Vault") {
        if mynote_core::secure_vault::header(v.root())
            .map(|h| h.id)
            .ok()
            .as_deref()
            != expected.to_str().ok()
        {
            return (StatusCode::LOCKED, Json(json!({"error":"VAULT_LOCKED"}))).into_response();
        }
    }
    let method = if req.is_array() {
        "batch"
    } else {
        req.get("method").and_then(|v| v.as_str()).unwrap_or("mcp")
    };
    let (resp_opt, events) = handle_mcp_payload(&v, &req);
    drop(v);
    state.record_api_log("POST", &format!("/mcp ({})", method), 200);
    for ev in events {
        state.emit_event(ev);
    }
    match resp_opt {
        Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;
    use mynote_core::{
        AppConfig, Vault,
        key_manager::{KeyManager, VaultMode},
    };
    #[test]
    fn disabled_listener_releases_port_and_disconnects_events() -> anyhow::Result<()> {
        use std::{
            io::{Read, Write},
            net::{TcpListener, TcpStream},
            time::Duration,
        };
        let temp = tempfile::tempdir()?;
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let cfg = AppConfig {
            api_port: port,
            vault_path: temp.path().to_owned(),
            ..Default::default()
        };
        let token = cfg.api_token.clone();
        let state = Arc::new(AppBackend {
            vault: Vault::open(cfg.vault_path.clone())?.into(),
            config: cfg.into(),
            events: tokio::sync::broadcast::channel(8).0,
            api_log: Default::default(),
            api_port_tx: Default::default(),
            api_bind_error: Default::default(),
            hotkey_rx: Default::default(),
            hotkey_reload_tx: Default::default(),
            tray_rx: Default::default(),
            card_action_tx: std::sync::mpsc::channel().0,
            card_action_rx: Default::default(),
            unlocked_passwords: Default::default(),
            unlocked_plaintexts: Default::default(),
            open_card_note_ids: Default::default(),
            active_note_dir: Default::default(),
            last_internal_write_ms: Default::default(),
        });
        spawn_api_server(state.clone());
        let tx = state.api_port_tx.lock().unwrap().as_ref().unwrap().clone();
        assert_eq!(*tx.borrow(), 0);
        let set = |n| {
            state.config.write().unwrap().api_enabled = n != 0;
            tx.send(n).unwrap();
        };
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let wait = |open| -> anyhow::Result<Option<TcpStream>> {
            for _ in 0..100 {
                if open {
                    if let Ok(s) = TcpStream::connect_timeout(&address, Duration::from_millis(35)) {
                        s.set_read_timeout(Some(Duration::from_secs(3)))?;
                        return Ok(Some(s));
                    }
                } else if TcpListener::bind(address).is_ok() {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            anyhow::bail!("API port did not switch")
        };
        wait(false)?;
        set(port);
        let mut socket = wait(true)?.unwrap();
        write!(
            socket,
            "GET /v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        )?;
        let mut buf = [0; 2048];
        let n = socket.read(&mut buf)?;
        assert!(String::from_utf8_lossy(&buf[..n]).contains("200 OK"));
        set(0);
        let mut response = Vec::new();
        socket.read_to_end(&mut response)?;
        drop(socket);
        wait(false)?;
        set(port);
        drop(wait(true)?);
        set(0);
        wait(false)?;
        state.api_port_tx.lock().unwrap().take();
        Ok(())
    }

    #[test]
    fn api_mcp_and_stream_gate() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "test-password")?;
        let vault = Vault::create_secure(&tmp.path().join("s"), key, &Default::default())?;
        let cfg = AppConfig {
            vault_path: vault.root().to_owned(),
            secure: true,
            api_enabled: true,
            api_opt_in: true,
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", cfg.api_token).parse()?,
        );
        let state = Arc::new(AppBackend {
            config: cfg.into(),
            vault: vault.into(),
            events: tokio::sync::broadcast::channel(8).0,
            api_log: Default::default(),
            api_port_tx: Default::default(),
            api_bind_error: Default::default(),
            hotkey_rx: Default::default(),
            hotkey_reload_tx: Default::default(),
            tray_rx: Default::default(),
            card_action_tx: std::sync::mpsc::channel().0,
            card_action_rx: Default::default(),
            unlocked_passwords: Default::default(),
            unlocked_plaintexts: Default::default(),
            open_card_note_ids: Default::default(),
            active_note_dir: Default::default(),
            last_internal_write_ms: Default::default(),
        });
        let rt = tokio::runtime::Runtime::new()?;
        let mcp = || {
            rt.block_on(mcp_endpoint(
                State(state.clone()),
                headers.clone(),
                Json(json!({"id":1,"jsonrpc":"2.0","method":"tools/list"})),
            ))
            .into_response()
            .status()
        };
        assert!(mcp().is_success());
        state.vault.read().unwrap().lock();
        assert_eq!(mcp(), StatusCode::LOCKED);
        assert_eq!(
            check_auth(&state, &headers, None).unwrap_err().0,
            StatusCode::LOCKED
        );
        assert!(matches!(
            rt.block_on(sse_events(
                State(state.clone()),
                headers.clone(),
                Query(TokenQuery { token: None })
            )),
            Err(StatusCode::LOCKED)
        ));
        state.vault.read().unwrap().unlock("test-password")?;
        assert!(mcp().is_success());
        assert!(check_auth(&state, &HeaderMap::new(), None).is_err());
        Ok(())
    }
}
