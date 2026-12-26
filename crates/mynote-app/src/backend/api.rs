//! HTTP REST API, SSE event stream, and Streamable HTTP MCP endpoint.
//! Listens on `127.0.0.1:<api_port>` with live port hot-reload and constant-time Bearer auth.

use super::AppBackend;
use axum::extract::{ConnectInfo, Path, Query, State};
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
        .map(|c| if c.local_api() { c.api_port } else { 0 })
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
                        let _ = axum::serve(
                            listener,
                            app.into_make_service_with_connect_info::<SocketAddr>(),
                        )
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
            get(get_note).patch(update_note).delete(deny_delete),
        )
        .route("/v1/notes/{id}/archive", post(archive_note))
        .route("/v1/archive", get(list_archived))
        .route("/v1/proposals/{id}", get(get_proposal_status))
        .route("/v1/tasks", get(list_tasks))
        .route("/v1/todos", get(list_todos).post(create_todo))
        .route(
            "/v1/todos/{id}",
            axum::routing::patch(update_todo).delete(deny_delete),
        )
        .route("/v1/trash", get(list_trash))
        .route("/v1/trash/{id}/restore", post(restore_trash_note))
        .route(
            "/v1/folders",
            get(list_folders)
                .post(create_folder)
                .patch(rename_folder)
                .delete(deny_delete),
        )
        .route(
            "/v1/tags",
            get(list_tags).patch(rename_tag).delete(deny_delete),
        )
        .route("/v1/events", get(sse_events))
        .route("/mcp", post(mcp_endpoint).delete(mcp_delete))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_and_security_middleware,
        ))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

async fn rate_limit_and_security_middleware(
    State(state): State<Arc<AppBackend>>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let client_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let ip_scope = format!("api-ip:{client_ip}");

    if let Err(wait) = state.auth_limiter.check(&ip_scope) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "IP_LOCKED",
                "message": super::AuthRateLimiter::format_lockout_zh("API 访问", wait),
                "retryAfter": wait,
            })),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        apply_security_headers(resp.headers_mut());
        return resp;
    }

    if let Err(wait) = state.auth_limiter.check_ip_rate(&client_ip, 300) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "RATE_LIMITED",
                "message": "请求过于频繁，请稍后重试",
                "retryAfter": wait,
            })),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        apply_security_headers(resp.headers_mut());
        return resp;
    }

    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if resp.status() == StatusCode::UNAUTHORIZED {
        if let Some(lock_secs) = state.auth_limiter.record_api_ip_failure(&ip_scope) {
            resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": "IP_LOCKED",
                    "message": super::AuthRateLimiter::format_lockout_zh("API 认证", lock_secs),
                    "retryAfter": lock_secs,
                })),
            )
                .into_response();
            if let Ok(v) = HeaderValue::from_str(&lock_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
        }
    } else if resp.status().is_success() && path != "/v1/health" {
        state.auth_limiter.record_success(&ip_scope);
    }
    apply_security_headers(resp.headers_mut());
    resp
}

fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

async fn cors_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    let mut origins = req.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next().cloned();
    if origins.next().is_some()
        || origin
            .as_ref()
            .is_some_and(|value| !value.to_str().is_ok_and(local_origin))
    {
        let mut resp = StatusCode::FORBIDDEN.into_response();
        apply_security_headers(resp.headers_mut());
        return resp;
    }
    let mut resp = if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_security_headers(resp.headers_mut());
        resp
    } else {
        next.run(req).await
    };
    resp.headers_mut()
        .append(header::VARY, HeaderValue::from_static("Origin"));
    if let Some(origin) = origin {
        apply_cors_headers(resp.headers_mut(), origin);
    }
    resp
}

fn local_origin(value: &str) -> bool {
    let Some(authority) = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
    else {
        return false;
    };
    let host = match authority.split_once(':') {
        Some((host, port))
            if port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok() =>
        {
            host
        }
        Some(_) => return false,
        None => authority,
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1"
}

fn apply_cors_headers(headers: &mut HeaderMap, origin: HeaderValue) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-MyNote-Vault",
        ),
    );
}

// SSE clients without header support can use the legacy query parameter.
// Never fall back to it when an explicit Authorization header is invalid.
fn bearer_token<'a>(headers: &'a HeaderMap, query_token: Option<&'a str>) -> Option<&'a str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return query_token.filter(|token| !token.is_empty());
    };
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty()).then_some(token)
}

fn check_auth(
    state: &AppBackend,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<(), (StatusCode, &'static str)> {
    let cfg = state
        .config
        .read()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Internal config error"))?;
    if !cfg.local_api() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "API is disabled"));
    }
    if let Some(tok) = bearer_token(headers, query_token)
        && ct_eq(tok, &cfg.api_token)
    {
        drop(cfg);
        if state.api_locked() {
            return Err((StatusCode::LOCKED, "VAULT_LOCKED"));
        }
        return Ok(());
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
    let (enabled, port, is_cloud) = state
        .config
        .read()
        .map(|c| (c.local_api(), c.api_port, c.local_path.is_some()))
        .unwrap_or((false, 7878, false));
    Json(json!({
        "ok": true,
        "app": "MyNote",
        "engine": "gpui",
        "space": if is_cloud { "cloud" } else { "local" },
        "locked": state.api_locked(),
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
    archived: Option<bool>,
    source: Option<String>,
    limit: Option<usize>,
}

// Check the active space and lock state again under the vault guard. A login or
// lock can finish between authenticating an HTTP request and acquiring the lock.
macro_rules! local_vault {
    ($state:expr, $access:ident) => {{
        let guard = $state.vault.$access().unwrap();
        if !$state.config.read().unwrap().local_api() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if $state.is_app_locked() || guard.locked() {
            return (StatusCode::LOCKED, Json(json!({ "error": "VAULT_LOCKED" }))).into_response();
        }
        guard
    }};
}

async fn list_notes(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> impl IntoResponse {
    let log_path = "/v1/notes";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", log_path, err);
    }
    let filter = SearchFilter {
        query: q.q,
        folder: q.folder,
        tag: q.tag,
        pinned: q.pinned,
        archived: q.archived,
        source: q.source,
        limit: q.limit,
    };
    match local_vault!(state, read).list_notes(&filter) {
        Ok(notes) => {
            state.record_api_log("GET", log_path, 200);
            (StatusCode::OK, Json(json!({ "notes": notes }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", log_path, 500);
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
    let log_path = "/v1/notes/{id}";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", log_path, err);
    }
    match local_vault!(state, read).get_note(&id) {
        Ok(note) => {
            state.record_api_log("GET", log_path, 200);
            (StatusCode::OK, Json(json!(sanitize_note(note)))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", log_path, 404);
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
    match local_vault!(state, write).create_note(input) {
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
    let log_path = "/v1/notes/{id}";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "PATCH", log_path, err);
    }
    let input = UpdateNoteInput {
        title: p.title,
        body: p.body.or(p.content),
        append: p.append,
        folder: p.folder,
        pinned: p.pinned,
        tags: p.tags,
    };
    if !input.only_append() {
        let result = local_vault!(state, write).propose(&id, input, "API");
        let (code, data) = match result {
            Ok(id) => (StatusCode::ACCEPTED, json!({"id":id,"status":"pending"})),
            Err(error) if error.to_string().contains("已加密") => {
                (StatusCode::FORBIDDEN, json!({"error":error.to_string()}))
            }
            Err(error) => (StatusCode::BAD_REQUEST, json!({"error":error.to_string()})),
        };
        state.record_api_log("PATCH", log_path, code.as_u16());
        return (code, Json(data)).into_response();
    }
    match local_vault!(state, write).update_from(&id, input, None, "API") {
        Ok(note) => {
            state.record_api_log("PATCH", log_path, 200);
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
            state.record_api_log("PATCH", log_path, code.as_u16());
            (code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

async fn deny_delete(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "DELETE", "/v1/*", err);
    }
    state.record_api_log("DELETE", "/v1/*", 403);
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error":"外部删除已禁用，请在 MyNote 中操作"})),
    )
        .into_response()
}

async fn list_trash(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/trash", err);
    }
    match local_vault!(state, read).list_trash() {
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

#[derive(Deserialize)]
struct ArchiveBody {
    archived: Option<bool>,
}

async fn archive_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let log_path = "/v1/notes/{id}/archive";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", log_path, err);
    }
    let archived = if body.is_empty() {
        true
    } else {
        match serde_json::from_slice::<ArchiveBody>(&body) {
            Ok(parsed) => parsed.archived.unwrap_or(true),
            Err(e) => {
                state.record_api_log("POST", log_path, 400);
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("Invalid JSON body: {e}") })),
                )
                    .into_response();
            }
        }
    };
    match local_vault!(state, write).archive_note(&id, archived) {
        Ok(note) => {
            state.record_api_log("POST", log_path, 200);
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
            let code = if msg.contains("not found") || msg.contains("Not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            state.record_api_log("POST", log_path, code.as_u16());
            (code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
}

async fn list_archived(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<LimitQuery>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/archive", err);
    }
    let filter = SearchFilter {
        archived: Some(true),
        limit: q.limit,
        ..Default::default()
    };
    match local_vault!(state, read).list_notes(&filter) {
        Ok(notes) => {
            state.record_api_log("GET", "/v1/archive", 200);
            (StatusCode::OK, Json(json!({ "notes": notes }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/archive", 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn get_proposal_status(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let log_path = "/v1/proposals/{id}";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", log_path, err);
    }
    match local_vault!(state, read).review_status(&id) {
        Ok(status) => {
            state.record_api_log("GET", log_path, 200);
            (StatusCode::OK, Json(json!({ "id": id, "status": status }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", log_path, 404);
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct TaskQuery {
    checked: Option<bool>,
    limit: Option<usize>,
}

async fn list_tasks(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<TaskQuery>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/tasks", err);
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut results = Vec::new();
    let res = local_vault!(state, read).list_with_visitor(&SearchFilter::default(), |note| {
        if note.encrypted || results.len() >= limit {
            return;
        }
        for task in mynote_core::knowledge::Document::parse(note).tasks {
            if q.checked.is_none_or(|c| task.checked == c) {
                results.push(json!({"id": note.id, "title": note.title, "task": task}));
                if results.len() >= limit {
                    break;
                }
            }
        }
    });
    match res {
        Ok(_) => {
            state.record_api_log("GET", "/v1/tasks", 200);
            (StatusCode::OK, Json(json!({ "tasks": results }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/tasks", 500);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct TodoQuery {
    done: Option<bool>,
    date: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

async fn list_todos(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Query(q): Query<TodoQuery>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/todos", err);
    }
    match local_vault!(state, read).list_todos_filtered(
        q.done,
        q.date.as_deref(),
        q.q.as_deref(),
        q.limit.or(Some(100)),
    ) {
        Ok(todos) => {
            state.record_api_log("GET", "/v1/todos", 200);
            (StatusCode::OK, Json(json!({ "todos": todos }))).into_response()
        }
        Err(e) => {
            state.record_api_log("GET", "/v1/todos", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ApiCreateTodo {
    text: String,
    date: Option<String>,
}

async fn create_todo(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(p): Json<ApiCreateTodo>,
) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", "/v1/todos", err);
    }
    match local_vault!(state, write).create_todo_item(&p.text, p.date.as_deref()) {
        Ok(todo) => {
            state.record_api_log("POST", "/v1/todos", 201);
            state.emit_event(VaultEvent {
                kind: "todos_changed".into(),
                note_id: None,
                title: Some(todo.text.clone()),
                source: Some("api".into()),
            });
            (StatusCode::CREATED, Json(json!(todo))).into_response()
        }
        Err(e) => {
            state.record_api_log("POST", "/v1/todos", 400);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ApiUpdateTodo {
    text: Option<String>,
    date: Option<String>,
    done: Option<bool>,
}

async fn update_todo(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(p): Json<ApiUpdateTodo>,
) -> impl IntoResponse {
    let log_path = "/v1/todos/{id}";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "PATCH", log_path, err);
    }
    match local_vault!(state, write).update_todo_item(
        &id,
        p.text.as_deref(),
        p.date.as_deref(),
        p.done,
    ) {
        Ok(todo) => {
            state.record_api_log("PATCH", log_path, 200);
            state.emit_event(VaultEvent {
                kind: "todos_changed".into(),
                note_id: None,
                title: Some(todo.text.clone()),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!(todo))).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            let code = if msg.contains("找不到") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            state.record_api_log("PATCH", log_path, code.as_u16());
            (code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

async fn restore_trash_note(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let log_path = "/v1/trash/{id}/restore";
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "POST", log_path, err);
    }
    match local_vault!(state, write).restore_note(&id) {
        Ok(note) => {
            state.record_api_log("POST", log_path, 200);
            state.emit_event(VaultEvent {
                kind: "created".into(),
                note_id: Some(note.id.clone()),
                title: Some(note.title.clone()),
                source: Some("api".into()),
            });
            (StatusCode::OK, Json(json!(sanitize_note(note)))).into_response()
        }
        Err(e) => {
            state.record_api_log("POST", log_path, 404);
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
    match local_vault!(state, read).list_folders() {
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
    match local_vault!(state, write).create_folder(&p.path) {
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
    match local_vault!(state, write).rename_folder(&p.old_path, &p.new_path) {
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

async fn list_tags(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(err) = check_auth(&state, &headers, None) {
        return auth_err_resp(&state, "GET", "/v1/tags", err);
    }
    match local_vault!(state, read).list_tags() {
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
    match local_vault!(state, write).rename_tag(&p.old_tag, &p.new_tag) {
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
            Ok(ev) => !matches!(
                ev.kind.as_str(),
                "vault_locked" | "vault_changed" | "api_token_changed"
            ),
            // A missed event may have revoked access or switched the active vault.
            Err(_) => false,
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

fn mcp_bearer(headers: &HeaderMap) -> &str {
    bearer_token(headers, None).unwrap_or_default()
}

async fn mcp_delete(State(state): State<Arc<AppBackend>>, headers: HeaderMap) -> impl IntoResponse {
    let vault = state.vault.read().unwrap();
    if !state.config.read().unwrap().local_api() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    if state.is_app_locked() || vault.locked() {
        return StatusCode::LOCKED;
    }
    if vault.authorize_mcp(mcp_bearer(&headers)).is_err() {
        return StatusCode::UNAUTHORIZED;
    }
    StatusCode::NO_CONTENT
}

async fn mcp_endpoint(
    State(state): State<Arc<AppBackend>>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> impl IntoResponse {
    let v = state.vault.write().unwrap();
    if !state.config.read().unwrap().local_api() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if state.is_app_locked()
        || v.locked()
        || headers.get("X-MyNote-Vault").is_some_and(|expected| {
            !mynote_core::secure_vault::header(v.root())
                .is_ok_and(|h| Some(h.id.as_str()) == expected.to_str().ok())
        })
    {
        return (StatusCode::LOCKED, Json(json!({"error":"VAULT_LOCKED"}))).into_response();
    }
    let method = if req.is_array() {
        "batch"
    } else {
        req.get("method")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphabetic() || c == '/'))
            .unwrap_or("mcp")
    };
    let Ok((resp_opt, events)) = handle_mcp_payload(&v, &req, mcp_bearer(&headers)) else {
        drop(v);
        return auth_err_resp(
            &state,
            "POST",
            "/mcp",
            (StatusCode::UNAUTHORIZED, "Reauthorize MCP client"),
        );
    };
    drop(v);
    state.record_api_log(
        "POST",
        &format!("/mcp ({})", method),
        if resp_opt.is_some() { 200 } else { 202 },
    );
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
    fn malformed_or_duplicate_authorization_never_falls_back_to_query() {
        let mut headers = HeaderMap::new();
        let query = Some("legacy");
        assert_eq!(bearer_token(&headers, query), query);
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic token"),
        );
        assert_eq!(bearer_token(&headers, query), None);
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("BEARER first"),
        );
        assert_eq!(bearer_token(&headers, query), Some("first"));
        headers.append(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer second"),
        );
        assert_eq!(bearer_token(&headers, query), None);
        assert!(mcp_bearer(&headers).is_empty());
    }

    #[test]
    fn only_loopback_origins_are_accepted() {
        for local in [
            "http://127.0.0.1:8080",
            "https://localhost",
            "http://localhost:1234",
        ] {
            assert!(local_origin(local));
        }
        for other in [
            "null",
            "https://example.org",
            "http://localhost.invalid",
            "https://localhost:1234/path",
            "http://127.0.0.1:99999",
            "file://localhost",
        ] {
            assert!(!local_origin(other));
        }
    }

    #[test]
    fn http_note_lifecycle_and_mcp_share_one_vault() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let cfg = AppConfig {
            api_enabled: true,
            api_opt_in: true,
            api_port: port,
            vault_path: tmp.path().to_owned(),
            ..Default::default()
        };
        let token = cfg.api_token.clone();
        let vault = Vault::open(cfg.vault_path.clone())?;
        let state = Arc::new(AppBackend::new(cfg, vault));
        spawn_api_server(state.clone());
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        let url = format!("http://127.0.0.1:{port}");
        let request = |method, path: &str| {
            client
                .request(method, format!("{url}{path}"))
                .bearer_auth(&token)
        };
        for _ in 0..100 {
            if client.get(format!("{url}/v1/health")).send().is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let denied = request(Method::OPTIONS, "/mcp")
            .header("Origin", "https://example.org")
            .send()?;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(
            !denied
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        );
        let allowed = request(Method::OPTIONS, "/mcp")
            .header("Origin", "http://localhost:5173")
            .send()?;
        assert_eq!(
            allowed.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "http://localhost:5173"
        );
        let created: Value = request(Method::POST, "/v1/notes")
            .json(&json!({"title":"临时样例","body":"first","tags":["audit"],"folder":"演示/项目"}))
            .send()?
            .error_for_status()?
            .json()?;
        let id = created["id"].as_str().unwrap();
        let path = format!("/v1/notes/{id}");
        request(Method::PATCH, &path)
            .json(&json!({"append":"second"}))
            .send()?
            .error_for_status()?;
        let proposal = request(Method::PATCH, &path)
            .json(&json!({"pinned":true}))
            .send()?;
        assert_eq!(proposal.status(), StatusCode::ACCEPTED);
        let proposal: Value = proposal.json()?;
        {
            let vault = state.vault.read().unwrap();
            assert!(!vault.get_note(id)?.pinned);
            vault.resolve_review(proposal["id"].as_str().unwrap(), true)?;
        }
        request(Method::PATCH, "/v1/tags")
            .json(&json!({"oldTag":"audit","newTag":"checked"}))
            .send()?
            .error_for_status()?;
        assert_eq!(
            request(Method::POST, "/mcp")
                .json(&json!({}))
                .send()?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let mcp_token = state.vault.read().unwrap().grant_mcp("HTTP", None)?;
        let response: Value = client
            .post(format!("{url}/mcp"))
            .bearer_auth(mcp_token)
            .json(&json!({
                "jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"read_note","arguments":{"id":id}}
            }))
            .send()?
            .error_for_status()?
            .json()?;
        let note: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())?;
        assert_eq!(note["tags"], json!(["checked"]));
        assert_eq!(note["pinned"], true);
        assert_eq!(note["body"].as_str().unwrap().trim(), "first\n\nsecond");
        assert_eq!(
            request(Method::DELETE, &path).send()?.status(),
            StatusCode::FORBIDDEN
        );
        state.vault.write().unwrap().delete_note(id)?;
        assert_eq!(
            request(Method::GET, &path).send()?.status(),
            StatusCode::NOT_FOUND
        );
        let restored: Value = request(Method::POST, &format!("/v1/trash/{id}/restore"))
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(restored["folder"], "演示/项目");
        let mut sse = request(Method::GET, "/v1/events")
            .send()?
            .error_for_status()?;
        state.config.write().unwrap().api_token = mynote_core::generate_token();
        state.vault_signal("api_token_changed");
        assert!(std::io::read_to_string(&mut sse)?.is_empty());
        assert_eq!(
            request(Method::GET, &path).send()?.status(),
            StatusCode::UNAUTHORIZED
        );
        state.api_port_tx.lock().unwrap().take().unwrap().send(0)?;
        Ok(())
    }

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
        let vault = Vault::open(cfg.vault_path.clone())?;
        let state = Arc::new(AppBackend::new(cfg, vault));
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
        let state = Arc::new(AppBackend::new(cfg, vault));
        let rt = tokio::runtime::Runtime::new()?;
        let mut mcp_headers = headers.clone();
        let client_token = state.vault.read().unwrap().grant_mcp("HTTP", None)?;
        mcp_headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {client_token}").parse()?,
        );
        let mcp = || {
            rt.block_on(mcp_endpoint(
                State(state.clone()),
                mcp_headers.clone(),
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
        // App Lock blocks REST API, SSE, and MCP with 423 even when the underlying vault stays unlocked (cloud space).
        state.set_app_locked(true);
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
        state.set_app_locked(false);
        assert!(mcp().is_success());
        assert!(check_auth(&state, &HeaderMap::new(), None).is_err());
        Ok(())
    }

    #[test]
    fn http_api_supports_todos_archive_tasks_proposals_and_cloud_vault_pinning()
    -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "cloud-pass")?;
        let vault_id = key.header.id.clone();
        let vault = Vault::create_secure(&tmp.path().join("cloud"), key, &Default::default())?;
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let cfg = AppConfig {
            api_enabled: true,
            api_opt_in: true,
            api_port: port,
            vault_path: vault.root().to_owned(),
            local_path: Some(tmp.path().to_owned()),
            secure: true,
            ..Default::default()
        };
        let token = cfg.api_token.clone();
        let state = Arc::new(AppBackend::new(cfg, vault));
        spawn_api_server(state.clone());
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        let url = format!("http://127.0.0.1:{port}");
        let request = |method, path: &str| {
            client
                .request(method, format!("{url}{path}"))
                .bearer_auth(&token)
        };
        for _ in 0..100 {
            if client.get(format!("{url}/v1/health")).send().is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let health: Value = client.get(format!("{url}/v1/health")).send()?.json()?;
        assert_eq!(health["space"], "cloud");
        assert_eq!(health["locked"], false);
        assert_eq!(health["apiEnabled"], true);

        // Create a note with a Markdown task, archive it, query archived & active lists, check tasks & proposals.
        let note: Value = request(Method::POST, "/v1/notes")
            .json(&json!({"title": "云端周报", "body": "- [ ] 跟进云端 MCP"}))
            .send()?
            .error_for_status()?
            .json()?;
        let note_id = note["id"].as_str().unwrap();

        let tasks: Value = request(Method::GET, "/v1/tasks?checked=false")
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);

        let proposal: Value = request(Method::PATCH, &format!("/v1/notes/{note_id}"))
            .json(&json!({"pinned": true}))
            .send()?
            .json()?;
        let prop_id = proposal["id"].as_str().unwrap();
        let prop_status: Value = request(Method::GET, &format!("/v1/proposals/{prop_id}"))
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(prop_status["status"], "pending");

        let archived: Value = request(Method::POST, &format!("/v1/notes/{note_id}/archive"))
            .send()?
            .error_for_status()?
            .json()?;
        assert!(archived["archivedAt"].as_i64().is_some());

        let only_archived: Value = request(Method::GET, "/v1/archive")
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(only_archived["notes"].as_array().unwrap().len(), 1);
        let only_active: Value = request(Method::GET, "/v1/notes?archived=false")
            .send()?
            .error_for_status()?
            .json()?;
        assert!(only_active["notes"].as_array().unwrap().is_empty());

        // Independent todos CRUD via REST API
        let created_todo: Value = request(Method::POST, "/v1/todos")
            .json(&json!({"text": "验证云端独立待办", "date": "2026-12-31"}))
            .send()?
            .error_for_status()?
            .json()?;
        let todo_id = created_todo["id"].as_str().unwrap();
        assert_eq!(created_todo["done"], false);

        let patched_todo: Value = request(Method::PATCH, &format!("/v1/todos/{todo_id}"))
            .json(&json!({"done": true}))
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(patched_todo["done"], true);

        let listed_todos: Value = request(Method::GET, "/v1/todos?done=true")
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(listed_todos["todos"].as_array().unwrap().len(), 1);

        assert_eq!(
            request(Method::DELETE, &format!("/v1/todos/{todo_id}"))
                .send()?
                .status(),
            StatusCode::FORBIDDEN
        );

        // Cloud MCP with X-MyNote-Vault pinning works for matching vault & rejects mismatched vault with 423.
        let mcp_token = state.vault.read().unwrap().grant_mcp("HTTP", None)?;
        let mcp_ok = client
            .post(format!("{url}/mcp"))
            .bearer_auth(&mcp_token)
            .header("X-MyNote-Vault", &vault_id)
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "list_todos", "arguments": {"done": true}}
            }))
            .send()?;
        assert_eq!(mcp_ok.status(), StatusCode::OK);
        let mcp_wrong_vault = client
            .post(format!("{url}/mcp"))
            .bearer_auth(&mcp_token)
            .header("X-MyNote-Vault", "00000000000000000000000000000000")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()?;
        assert_eq!(mcp_wrong_vault.status(), StatusCode::LOCKED);

        // App lock immediately blocks both REST & MCP with 423
        state.set_app_locked(true);
        assert_eq!(
            request(Method::GET, "/v1/todos").send()?.status(),
            StatusCode::LOCKED
        );
        assert_eq!(
            client
                .post(format!("{url}/mcp"))
                .bearer_auth(&mcp_token)
                .header("X-MyNote-Vault", &vault_id)
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
                .send()?
                .status(),
            StatusCode::LOCKED
        );

        state.api_port_tx.lock().unwrap().take().unwrap().send(0)?;
        Ok(())
    }

    #[test]
    fn api_locks_ip_after_repeated_bad_tokens() -> anyhow::Result<()> {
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
        let vault = Vault::open(cfg.vault_path.clone())?;
        let state = Arc::new(AppBackend::new(cfg, vault));
        spawn_api_server(state.clone());
        let tx = state.api_port_tx.lock().unwrap().as_ref().unwrap().clone();
        state.config.write().unwrap().api_enabled = true;
        tx.send(port).unwrap();

        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let send_bad = || -> anyhow::Result<String> {
            for _ in 0..80 {
                if let Ok(mut s) = TcpStream::connect_timeout(&address, Duration::from_millis(40)) {
                    s.set_read_timeout(Some(Duration::from_secs(2)))?;
                    write!(
                        s,
                        "GET /v1/notes HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer wrong-token\r\nConnection: close\r\n\r\n"
                    )?;
                    let mut buf = String::new();
                    let _ = s.read_to_string(&mut buf);
                    return Ok(buf);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            anyhow::bail!("could not connect to local API")
        };

        for _ in 0..4 {
            let resp = send_bad()?;
            assert!(resp.contains("401 Unauthorized"), "unexpected: {resp}");
            assert!(resp.contains("x-content-type-options: nosniff"));
        }
        // 5th bad attempt triggers IP lockout and 6th stays locked with 429 + Retry-After
        for _ in 0..2 {
            let locked_resp = send_bad()?;
            assert!(
                locked_resp.contains("429 Too Many Requests"),
                "expected 429 lockout, got: {locked_resp}"
            );
            assert!(locked_resp.to_ascii_lowercase().contains("retry-after:"));
            assert!(locked_resp.contains("x-content-type-options: nosniff"));
        }

        let _ = tx.send(0);
        state.api_port_tx.lock().unwrap().take();
        Ok(())
    }
}
