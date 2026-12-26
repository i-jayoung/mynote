use anyhow::{Context, Result, ensure};
use mynote_core::{
    AppConfig, CreateNoteInput,
    key_manager::{
        capture::{ENDPOINT, Writer},
        valid_id,
    },
    mcp::{scoped_tool_definitions, tool_definitions},
};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopState {
    Locked,
    Unavailable,
}

enum DesktopResult {
    Response(Option<Value>),
    Locked,
    Unauthorized,
    Unavailable,
}

fn deliver(
    client: &Client,
    endpoint: &str,
    writer: &Writer,
    mut args: Value,
    mcp: bool,
) -> Result<Value> {
    if let Some(obj) = args.as_object_mut()
        && !obj.contains_key("body")
        && let Some(content) = obj.remove("content")
    {
        obj.insert("body".into(), content);
    }
    ensure!(
        args.as_object()
            .is_some_and(|a| a.keys().all(|key| matches!(
                key.as_str(),
                "title" | "body" | "folder" | "pinned" | "tags"
            ))),
        "无效的投递字段"
    );
    let mut note: CreateNoteInput =
        serde_json::from_value(args).map_err(|_| anyhow::anyhow!("字段格式错误"))?;
    note.source = Some(if mcp { "mcp" } else { "api" }.into());
    let item = writer.encrypt(note)?;
    let res = client
        .post(endpoint)
        .bearer_auth(writer.bearer())
        .json(&item)
        .send()?;
    ensure!(
        res.status().is_success(),
        "投递未确认，HTTP {}",
        res.status().as_u16()
    );
    let receipt: Value = res.json()?;
    ensure!(
        receipt["id"] == item.id && matches!(receipt["status"].as_str(), Some("queued" | "merged")),
        "投递未确认"
    );
    Ok(json!({"id": item.id, "status": receipt["status"]}))
}

fn active_desktop_port(expected_vault_id: &str) -> Option<u16> {
    let cfg = AppConfig::load().ok()?;
    if !cfg.local_api() || !cfg.secure {
        return None;
    }
    let header = mynote_core::secure_vault::header(&cfg.vault_path).ok()?;
    (header.id == expected_vault_id).then_some(cfg.api_port)
}

fn call_desktop(
    client: &Client,
    port: u16,
    vault_id: &str,
    token: &str,
    payload: &Value,
) -> DesktopResult {
    let res = match client
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .bearer_auth(token)
        .header("X-MyNote-Vault", vault_id)
        .json(payload)
        .send()
    {
        Ok(r) => r,
        Err(_) => return DesktopResult::Unavailable,
    };
    match res.status().as_u16() {
        202 => DesktopResult::Response(None),
        423 => DesktopResult::Locked,
        401 => DesktopResult::Unauthorized,
        503 => DesktopResult::Unavailable,
        code if (200..300).contains(&code) => match res.json::<Value>() {
            Ok(v) => DesktopResult::Response(Some(v)),
            Err(_) => DesktopResult::Unavailable,
        },
        _ => DesktopResult::Unavailable,
    }
}

fn rpc_write_only(req: &Value, client: &Client, endpoint: &str, writer: &Writer) -> Option<Value> {
    let id = req.get("id")?;
    let error = |code: i32, msg: &str| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}))
    };
    if req["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number() || id.is_null()) {
        return error(-32600, "Invalid request");
    }
    let params = &req["params"];
    let out = match req["method"].as_str()? {
        "initialize" => {
            json!({
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mynote-cloud", "version": env!("CARGO_PKG_VERSION")},
                "protocolVersion": params["protocolVersion"]
                    .as_str()
                    .filter(|s| matches!(*s, "2025-03-26" | "2025-06-18" | "2025-11-25"))
                    .unwrap_or("2024-11-05")
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({
                "tools": [{
                    "name": "create_note",
                    "description": "Encrypt and queue a new Markdown note. It appears after desktop sync. No read or update access.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": {"type": "string"},
                            "body": {"type": "string"},
                            "tags": {"type": "array", "items": {"type": "string"}},
                            "folder": {"type": "string"},
                            "pinned": {"type": "boolean"}
                        },
                        "additionalProperties": false
                    }
                }]
            })
        }
        "tools/call" if params["name"] == "create_note" => {
            match deliver(client, endpoint, writer, params["arguments"].clone(), true) {
                Ok(receipt) => json!({"content": [{"type": "text", "text": receipt.to_string()}]}),
                Err(e) => {
                    json!({"isError": true, "content": [{"type": "text", "text": e.to_string()}]})
                }
            }
        }
        "tools/call" => return error(-32602, "Cloud write-only mode only supports create_note"),
        _ => return error(-32601, "Method not found"),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": out}))
}

fn rpc_hybrid_fallback(
    req: &Value,
    state: DesktopState,
    cloud_client: &Client,
    endpoint: &str,
    writer: Option<&Writer>,
) -> Option<Value> {
    if req["jsonrpc"] != "2.0"
        || !req["method"].is_string()
        || req
            .get("id")
            .is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null()))
    {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request" }
        }));
    }
    let id = req.get("id")?;
    let method = req["method"].as_str()?;
    let params = &req["params"];

    let err_resp = |code: i64, msg: &str| {
        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        }))
    };

    let out = match method {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|s| matches!(*s, "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2024-11-05");
            json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": { "listChanged": true },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "mynote-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            let tools = if writer.is_some() {
                tool_definitions()
            } else {
                scoped_tool_definitions()
            };
            json!({ "tools": tools })
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            if name == "create_note"
                && let Some(w) = writer
            {
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match deliver(cloud_client, endpoint, w, args, true) {
                    Ok(mut receipt) => {
                        let (reason, note) = match state {
                            DesktopState::Locked => (
                                "desktop_locked",
                                "MyNote 桌面端当前已锁定，已本地加密投递至云端队列，解锁并同步后自动合并。",
                            ),
                            DesktopState::Unavailable => (
                                "desktop_offline",
                                "MyNote 桌面端当前离线、未开启 API 或未处于此云端空间，已本地加密投递至云端队列，桌面端同步后自动合并。",
                            ),
                        };
                        if let Some(obj) = receipt.as_object_mut() {
                            obj.insert("mode".into(), json!("cloud_fallback"));
                            obj.insert("reason".into(), json!(reason));
                            obj.insert("note".into(), json!(note));
                        }
                        json!({
                            "isError": false,
                            "content": [{"type": "text", "text": receipt.to_string()}]
                        })
                    }
                    Err(e) => json!({
                        "isError": true,
                        "content": [{"type": "text", "text": e.to_string()}]
                    }),
                }
            } else {
                let msg = match (state, writer.is_some()) {
                    (DesktopState::Locked, true) => {
                        "VAULT_LOCKED: MyNote 桌面端当前已锁定，无法读取或修改笔记；请先解锁桌面端（离线/锁定期间仅 create_note 可加密投递至云端队列）。"
                    }
                    (DesktopState::Locked, false) => {
                        "VAULT_LOCKED: MyNote 桌面端当前已锁定，请先在桌面端解锁后重试。"
                    }
                    (DesktopState::Unavailable, true) => {
                        "MyNote 桌面端当前离线、未开启 API 或未切换到此云端空间，无法读取、搜索或修改现有内容；离线期间仅支持 create_note 加密投递至云端队列。请打开桌面端并启用 API 后重试。"
                    }
                    (DesktopState::Unavailable, false) => {
                        "MyNote 桌面端当前离线、未开启 API 或未切换到此云端空间，请打开桌面端并启用 API 后重试。"
                    }
                };
                json!({
                    "isError": true,
                    "content": [{"type": "text", "text": msg}]
                })
            }
        }
        "resources/list" | "resources/read" | "prompts/list" | "prompts/get" => {
            let msg = match state {
                DesktopState::Locked => "VAULT_LOCKED",
                DesktopState::Unavailable => "MyNote desktop unavailable or API disabled",
            };
            return err_resp(-32001, msg);
        }
        _ => return err_resp(-32601, &format!("Method not found: {method}")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": out}))
}

fn error_for_payload(payload: &Value, code: i64, msg: &str) -> Option<Value> {
    if let Some(arr) = payload.as_array() {
        let errs: Vec<Value> = arr
            .iter()
            .filter_map(|item| {
                item.get("id").map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": code, "message": msg }
                    })
                })
            })
            .collect();
        (!errs.is_empty()).then_some(Value::Array(errs))
    } else {
        payload.get("id").map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": msg }
            })
        })
    }
}

struct CloudBridge {
    vault_id: Option<String>,
    mcp_token: Option<String>,
    writer: Option<Writer>,
    cloud_endpoint: String,
    desktop_client: Client,
    cloud_client: Client,
}

impl CloudBridge {
    fn handle_payload(
        &self,
        payload: &Value,
        resolve_port: &impl Fn(&str) -> Option<u16>,
    ) -> Option<Value> {
        if let (Some(token), Some(vault_id)) = (self.mcp_token.as_deref(), self.vault_id.as_deref())
        {
            let desktop = match resolve_port(vault_id) {
                Some(port) => call_desktop(&self.desktop_client, port, vault_id, token, payload),
                None => DesktopResult::Unavailable,
            };
            let fallback_state = match desktop {
                DesktopResult::Response(resp) => return resp,
                DesktopResult::Unauthorized => {
                    return error_for_payload(
                        payload,
                        -32001,
                        "客户端未授权或授权已撤销，请在 MyNote 的 AI 与 MCP 设置中重新授权",
                    );
                }
                DesktopResult::Locked => DesktopState::Locked,
                DesktopResult::Unavailable => DesktopState::Unavailable,
            };
            if let Some(items) = payload.as_array() {
                if items.is_empty() || items.len() > 100 {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "Invalid Request: batch size must be 1 to 100" }
                    }));
                }
                let replies: Vec<Value> = items
                    .iter()
                    .filter_map(|item| {
                        rpc_hybrid_fallback(
                            item,
                            fallback_state,
                            &self.cloud_client,
                            &self.cloud_endpoint,
                            self.writer.as_ref(),
                        )
                    })
                    .collect();
                return (!replies.is_empty()).then_some(Value::Array(replies));
            }
            return rpc_hybrid_fallback(
                payload,
                fallback_state,
                &self.cloud_client,
                &self.cloud_endpoint,
                self.writer.as_ref(),
            );
        }

        // Write-only legacy cloud mode (MYNOTE_CLOUD_KEY without MYNOTE_MCP_TOKEN).
        let writer = self.writer.as_ref()?;
        if let Some(items) = payload.as_array() {
            let replies: Vec<Value> = items
                .iter()
                .filter_map(|item| {
                    rpc_write_only(item, &self.cloud_client, &self.cloud_endpoint, writer)
                })
                .collect();
            (!replies.is_empty()).then_some(Value::Array(replies))
        } else {
            rpc_write_only(payload, &self.cloud_client, &self.cloud_endpoint, writer)
        }
    }
}

fn parse_vault_id_arg(args: &[String]) -> Result<Option<String>> {
    for i in 0..args.len() {
        if args[i] == "--vault-id" {
            let id = args
                .get(i + 1)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .context("缺少 --vault-id 参数值")?;
            ensure!(valid_id(id), "无效的云端空间编号");
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

pub fn run(single: bool) -> Result<()> {
    let cloud_client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()?;

    if single {
        let writer = Writer::parse(
            &std::env::var("MYNOTE_CLOUD_KEY")
                .context("缺少 MYNOTE_CLOUD_KEY，请从账号的 API 设置复制")?,
        )?;
        let input = io::stdin().lock();
        let mut data = Vec::new();
        input.take(1_048_577).read_to_end(&mut data)?;
        ensure!(data.len() <= 1_048_576, "输入过大");
        let args =
            serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("请输入一条 UTF-8 JSON"))?;
        println!(
            "{}",
            deliver(&cloud_client, ENDPOINT, &writer, args, false)?
        );
        return Ok(());
    }

    let args: Vec<String> = std::env::args().collect();
    let arg_vault_id = parse_vault_id_arg(&args)?;
    let writer = match std::env::var("MYNOTE_CLOUD_KEY") {
        Ok(raw) if !raw.trim().is_empty() => Some(Writer::parse(&raw)?),
        _ => None,
    };
    let mcp_token = std::env::var("MYNOTE_MCP_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if let (Some(arg_id), Some(w)) = (arg_vault_id.as_deref(), writer.as_ref()) {
        ensure!(
            arg_id == w.vault_id(),
            "--vault-id 与 MYNOTE_CLOUD_KEY 所属云端空间不一致"
        );
    }
    let vault_id = arg_vault_id.or_else(|| writer.as_ref().map(|w| w.vault_id().to_owned()));

    ensure!(
        writer.is_some() || (mcp_token.is_some() && vault_id.is_some()),
        "缺少 MYNOTE_MCP_TOKEN（需配合 --vault-id）或 MYNOTE_CLOUD_KEY，请从 MyNote 的 AI 与 MCP 设置复制配置"
    );

    let desktop_client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(20))
        .build()?;

    let bridge = CloudBridge {
        vault_id,
        mcp_token,
        writer,
        cloud_endpoint: ENDPOINT.to_owned(),
        desktop_client,
        cloud_client,
    };

    let mut input = io::stdin().lock();
    loop {
        let mut line = String::new();
        if input.by_ref().take(1_048_577).read_line(&mut line)? == 0 {
            break;
        }
        ensure!(line.len() <= 1_048_576, "输入过大");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let out = match serde_json::from_str::<Value>(trimmed) {
            Ok(payload) => match bridge.handle_payload(&payload, &active_desktop_port) {
                Some(reply) => reply,
                None => continue,
            },
            Err(_) => {
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})
            }
        };
        println!("{out}");
        io::stdout().flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mynote_core::key_manager::{KeyManager, VaultMode, id};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicU16, AtomicUsize, Ordering},
    };

    fn spawn_http_mock(
        status: Arc<AtomicU16>,
        hits: Arc<AtomicUsize>,
        responder: impl Fn(&str) -> (u16, String) + Send + Sync + 'static,
    ) -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 16384];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                hits.fetch_add(1, Ordering::SeqCst);
                let forced = status.load(Ordering::SeqCst);
                let (code, resp_body) = if forced != 0 {
                    (forced, json!({"error": "forced"}).to_string())
                } else {
                    responder(body)
                };
                let reason = match code {
                    200 => "OK",
                    401 => "Unauthorized",
                    423 => "Locked",
                    _ => "Error",
                };
                let reply = format!(
                    "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
            }
        });
        (port, handle)
    }

    #[test]
    fn hybrid_cloud_bridge_proxies_online_falls_back_offline_and_respects_locks_and_revocation()
    -> Result<()> {
        let (keys, _) = KeyManager::create(VaultMode::Secure, "fixture-pass")?;
        let writer = Writer::for_vault(&keys, &id())?;
        let vault_id = writer.vault_id().to_owned();

        let desktop_status = Arc::new(AtomicU16::new(0));
        let desktop_hits = Arc::new(AtomicUsize::new(0));
        let (desktop_port, _) =
            spawn_http_mock(desktop_status.clone(), desktop_hits.clone(), |body| {
                let req: Value = serde_json::from_str(body).unwrap();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": req["id"],
                    "result": {
                        "isError": false,
                        "content": [{"type": "text", "text": "{\"live\":true}"}]
                    }
                });
                (200, reply.to_string())
            });

        let cloud_status = Arc::new(AtomicU16::new(0));
        let cloud_hits = Arc::new(AtomicUsize::new(0));
        let (cloud_port, _) = spawn_http_mock(cloud_status.clone(), cloud_hits.clone(), |body| {
            let env: Value = serde_json::from_str(body).unwrap();
            let reply = json!({"id": env["id"], "status": "queued"});
            (200, reply.to_string())
        });

        let bridge = CloudBridge {
            vault_id: Some(vault_id.clone()),
            mcp_token: Some("mn_test_token".into()),
            writer: Some(writer),
            cloud_endpoint: format!("http://127.0.0.1:{cloud_port}/v1/notes"),
            desktop_client: Client::builder().no_proxy().build()?,
            cloud_client: Client::builder().no_proxy().build()?,
        };

        let search_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "search_notes", "arguments": {"query": "hello"}}
        });
        let create_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "create_note", "arguments": {"title": "离线记录", "body": "内容"}}
        });

        // 1. Desktop online: proxies full MCP directly without touching cloud fallback.
        let online_resp = bridge
            .handle_payload(&search_req, &|_| Some(desktop_port))
            .unwrap();
        assert!(
            online_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("\"live\":true")
        );
        assert_eq!(cloud_hits.load(Ordering::SeqCst), 0);

        // 2. Desktop offline: tools/list advertises full toolset, search errors clearly, create_note falls back to cloud capture!
        let list_req = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"});
        let list_resp = bridge.handle_payload(&list_req, &|_| None).unwrap();
        let names: Vec<&str> = list_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"list_todos"));
        assert!(names.contains(&"archive_note"));
        assert!(names.contains(&"create_note"));

        let offline_search = bridge.handle_payload(&search_req, &|_| None).unwrap();
        assert_eq!(offline_search["result"]["isError"], true);

        let offline_create = bridge.handle_payload(&create_req, &|_| None).unwrap();
        assert_eq!(offline_create["result"]["isError"], false);
        let fallback_payload: Value = serde_json::from_str(
            offline_create["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )?;
        assert_eq!(fallback_payload["status"], "queued");
        assert_eq!(fallback_payload["mode"], "cloud_fallback");
        assert_eq!(fallback_payload["reason"], "desktop_offline");
        assert_eq!(cloud_hits.load(Ordering::SeqCst), 1);

        // 3. Desktop locked (423): read/search returns VAULT_LOCKED, create_note still queues encrypted.
        desktop_status.store(423, Ordering::SeqCst);
        let locked_search = bridge
            .handle_payload(&search_req, &|_| Some(desktop_port))
            .unwrap();
        assert_eq!(locked_search["result"]["isError"], true);
        assert!(
            locked_search["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("VAULT_LOCKED")
        );

        let locked_create = bridge
            .handle_payload(&create_req, &|_| Some(desktop_port))
            .unwrap();
        assert_eq!(locked_create["result"]["isError"], false);
        let locked_payload: Value = serde_json::from_str(
            locked_create["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )?;
        assert_eq!(locked_payload["reason"], "desktop_locked");
        assert_eq!(cloud_hits.load(Ordering::SeqCst), 2);

        // 4. Desktop revoked token (401): explicitly rejected, never silently bypassed.
        desktop_status.store(401, Ordering::SeqCst);
        let revoked = bridge
            .handle_payload(&create_req, &|_| Some(desktop_port))
            .unwrap();
        assert_eq!(revoked["error"]["code"], -32001);
        assert_eq!(cloud_hits.load(Ordering::SeqCst), 2);
        Ok(())
    }
}

#[test]
fn cloud_advertises_only_create_and_rejects_reads() -> Result<()> {
    let writer = Writer::parse(&format!(
        "mn1.{}.{}.{}",
        "a".repeat(32),
        "b".repeat(32),
        "A".repeat(43)
    ))?;
    let client = Client::new();
    let call = |method: &str| {
        rpc_write_only(
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"name":"read_note"}}),
            &client,
            ENDPOINT,
            &writer,
        )
        .unwrap()
    };
    let reply = call("tools/list");
    assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["tools"][0]["name"], "create_note");
    assert_eq!(call("tools/call")["error"]["code"], -32602);
    assert!(deliver(&client, ENDPOINT, &writer, json!({"append":"abc"}), false).is_err());
    Ok(())
}
