use crate::clients::Client;
use crate::models::{CreateNoteInput, Note, SearchFilter, UpdateNoteInput, VaultEvent};
use crate::vault::Vault;
use serde_json::{Value, json};

const ENCRYPTED_NOTICE: &str = "[已加密笔记] 正文已在本地加密保护，无法通过 MCP 直接读取或修改正文；可查看标题、文件夹、标签及置顶状态。";

fn sanitize_note_for_external(mut n: Note) -> Note {
    if n.encrypted {
        n.body = ENCRYPTED_NOTICE.to_string();
    }
    n
}

/// Handles either a single MCP JSON-RPC 2.0 request object or a JSON-RPC batch array.
/// Returns `(Option<Value>, Vec<VaultEvent>)`.
pub fn handle_mcp_payload(
    vault: &Vault,
    payload: &Value,
    token: &str,
) -> anyhow::Result<(Option<Value>, Vec<VaultEvent>)> {
    let client = vault.authorize_mcp(token)?;
    Ok(handle_batch(vault, payload, &client))
}

fn handle_batch(
    vault: &Vault,
    payload: &Value,
    client: &Client,
) -> (Option<Value>, Vec<VaultEvent>) {
    if let Some(arr) = payload.as_array() {
        if arr.is_empty() || arr.len() > 100 {
            return (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "Invalid Request: batch size must be 1 to 100" }
                })),
                Vec::new(),
            );
        }
        let mut responses = Vec::new();
        let mut events = Vec::new();
        for item in arr {
            let (resp, ev) = handle_mcp_request(vault, item, client);
            if let Some(r) = resp {
                responses.push(r);
            }
            if let Some(e) = ev {
                events.push(e);
            }
        }
        let out = if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
        return (out, events);
    }

    let (resp, ev) = handle_mcp_request(vault, payload, client);
    (resp, ev.into_iter().collect())
}

/// Handles a single MCP JSON-RPC 2.0 request.
/// Returns `Some(response)` for requests (with `id`), `None` for notifications.
/// Also returns an optional `VaultEvent` if the tool mutated the vault.
fn handle_mcp_request(
    vault: &Vault,
    req: &Value,
    client: &Client,
) -> (Option<Value>, Option<VaultEvent>) {
    if req["jsonrpc"] != "2.0"
        || !req["method"].is_string()
        || req
            .get("id")
            .is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null()))
    {
        return (
            Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid Request" }
            })),
            None,
        );
    }
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = &req["params"];

    // Notifications (no id)
    let Some(id) = id else {
        return (None, None);
    };

    let (result, event): (Result<Value, (i64, String)>, Option<VaultEvent>) = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05");
            let version = match requested {
                "2025-03-26" | "2025-06-18" => requested,
                _ => "2024-11-05",
            };
            (
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "mynote-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                })),
                None,
            )
        }
        "ping" => (Ok(json!({})), None),
        "tools/list" => {
            let mut tools = tool_definitions();
            if let Some(items) = tools.as_array_mut() {
                items.retain(|item| client.tool(item["name"].as_str().unwrap_or_default()));
            }
            (Ok(json!({"tools":tools})), None)
        }
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let empty = json!({});
            let args = params.get("arguments").unwrap_or(&empty);
            call_tool(vault, name, args, client)
        }
        "resources/list" => match vault.list_notes(&SearchFilter::default()) {
            Ok(notes) => {
                let resources: Vec<Value> = notes
                    .into_iter()
                    .filter(|note| client.allows(&note.folder))
                    .map(|n| {
                        let lock_prefix = if n.encrypted { "[已加密] " } else { "" };
                        json!({
                            "uri": format!("mynote://notes/{}", n.id),
                            "name": if n.title.is_empty() { "无标题".to_string() } else { n.title },
                            "description": format!("{}[{}] {}", lock_prefix, n.folder, n.snippet),
                            "mimeType": "text/markdown"
                        })
                    })
                    .collect();
                (Ok(json!({ "resources": resources })), None)
            }
            Err(e) => (Err((-32603, e.to_string())), None),
        },
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            let note_id = uri.strip_prefix("mynote://notes/").unwrap_or(uri);
            match vault.get_note(note_id) {
                Ok(n) if client.allows(&n.folder) => {
                    let safe = sanitize_note_for_external(n);
                    (
                        Ok(json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "text/markdown",
                                "text": format!("# {}\n\n{}", safe.title, safe.body)
                            }]
                        })),
                        None,
                    )
                }
                _ => (Err((-32002, "找不到可访问的笔记".into())), None),
            }
        }
        "prompts/list" => (
            Ok(json!({
                "prompts": [
                    {
                        "name": "daily_summary",
                        "description": "Summarize recent MyNote notes and extract pending tasks into a new summary note"
                    },
                    {
                        "name": "organize_inbox",
                        "description": "Review notes in the default folder and suggest folders and tags"
                    }
                ]
            })),
            None,
        ),
        "prompts/get" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match name {
                "daily_summary" => (
                    Ok(json!({
                        "description": "Generate a daily summary from recent notes",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": "Use list_notes and read_note to review my recent notes in MyNote (skip encrypted notes), extract key highlights and unfinished `- [ ]` tasks, then use create_note to save a clean Markdown summary titled 'AI 每日摘要' without specifying a folder."
                            }
                        }]
                    })),
                    None,
                ),
                "organize_inbox" => (
                    Ok(json!({
                        "description": "Organize notes in Inbox",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!("Use list_folders and list_notes(folder={:?}) to inspect notes in my default folder. Suggest appropriate folders and tags, and update them after I confirm.",client.scope.as_deref().unwrap_or_else(||vault.default_folder()))
                            }
                        }]
                    })),
                    None,
                ),
                _ => (Err((-32602, format!("Unknown prompt: {}", name))), None),
            }
        }
        _ => (Err((-32601, format!("Method not found: {}", method))), None),
    };

    let response = match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, msg)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        }),
    };
    (Some(response), event)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name":"search_notes", "description":"Search ordinary Markdown including code. Returns snippets and zero-based UTF-8 byte offsets.",
            "inputSchema":{"type":"object","required":["query"],"properties":{"query":{"type":"string"},"limit":{"type":"integer"}}}
        },
        {
            "name":"list_tasks", "description":"List Markdown tasks outside fenced code, optionally filtered by completion.",
            "inputSchema":{"type":"object","properties":{"checked":{"type":"boolean"},"limit":{"type":"integer"}}}
        },
        {
            "name":"get_backlinks", "description":"Find notes with Wiki links to the given note ID.",
            "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"},"limit":{"type":"integer"}}}
        },
        {
            "name":"list_note_history","description":"List local revision timestamps and sources only, without historical text.",
            "inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}
        },
        {
            "name":"list_templates", "description":"List Markdown templates under 模板.",
            "inputSchema":{"type":"object","properties":{"limit":{"type":"integer"}}}
        },
        {
            "name": "list_notes",
            "description": "List or search notes in MyNote. Supports filtering by folder, tag, query, pinned status, source, and limit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Full-text search keyword (matches title/folder/tags only for encrypted notes)" },
                    "folder": { "type": "string", "description": "Folder path, e.g. '默认文件夹' or '工作/周报'" },
                    "tag": { "type": "string", "description": "Tag name without #" },
                    "pinned": { "type": "boolean" },
                    "source": { "type": "string", "enum": ["user", "api", "mcp"], "description": "Filter by note source" },
                    "limit": { "type": "integer", "default": 50 }
                }
            }
        },
        {
            "name": "read_note",
            "description": "Read full Markdown content and metadata of a note by its ID or exact title. Encrypted notes return metadata with a privacy notice instead of ciphertext.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Note ID or exact title" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "create_note",
            "description": "Create a new Markdown note in MyNote. Supports GFM tables, task lists, code blocks, and quotes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Note title" },
                    "body": { "type": "string", "description": "Markdown body content" },
                    "folder": { "type": "string", "description": "Omit to use the granted directory or the vault's default folder" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "pinned": { "type": "boolean", "default": false }
                },
                "required": ["title"]
            }
        },
        {
            "name": "update_note",
            "description": "Submit a change for local approval. Pending changes have not been applied. Encrypted notes are unavailable.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Note ID or exact title" },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "folder": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "pinned": { "type": "boolean" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "get_proposal_status",
            "description": "Check whether a proposal is pending, approved or rejected.",
            "inputSchema": {"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}
        },
        {
            "name": "append_to_note",
            "description": "Append Markdown content to the end of an existing unencrypted note without overwriting it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Note ID or exact title" },
                    "content": { "type": "string", "description": "Non-empty Markdown text to append" }
                },
                "required": ["id", "content"]
            }
        },
        {
            "name": "list_trash",
            "description": "List notes currently in MyNote's in-app Recycle Bin.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "restore_note",
            "description": "Restore a deleted note from MyNote's in-app Recycle Bin back to its original folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Trash note ID" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "list_folders",
            "description": "List all folders (including nested folders) and their note counts.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "create_folder",
            "description": "Create a new folder (supports nested paths like '工作/项目A').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Folder path relative to vault root" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "rename_folder",
            "description": "Rename or move a folder path within the vault.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_path": { "type": "string", "description": "Existing folder path" },
                    "new_path": { "type": "string", "description": "New folder path" }
                },
                "required": ["old_path", "new_path"]
            }
        },
        {
            "name": "list_tags",
            "description": "List all tags used across notes with their counts.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "rename_tag",
            "description": "Rename a tag across all notes in the vault.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_tag": { "type": "string", "description": "Existing tag name (without #)" },
                    "new_tag": { "type": "string", "description": "New tag name (without #)" }
                },
                "required": ["old_tag", "new_tag"]
            }
        },
        {
            "name": "get_vault_info",
            "description": "Get the vault directory path, total notes, encrypted notes, trash count, folders, and tags count.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

fn tool_ok(val: Value) -> Result<Value, (i64, String)> {
    let text = serde_json::to_string_pretty(&val).unwrap_or_default();
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    }))
}

fn tool_err(msg: String) -> Result<Value, (i64, String)> {
    Ok(json!({
        "content": [{ "type": "text", "text": msg }],
        "isError": true
    }))
}

fn query_knowledge(
    vault: &Vault,
    name: &str,
    args: &Value,
    client: &Client,
) -> anyhow::Result<Value> {
    use crate::knowledge::{Document, locate, snippet};
    let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
    let query = args["query"].as_str().unwrap_or("").trim().to_lowercase();
    let filter = SearchFilter {
        folder: (name == "list_templates").then(|| "模板".to_owned()),
        query: (name == "search_notes").then(|| query.clone()),
        ..Default::default()
    };
    anyhow::ensure!(
        name != "search_notes" || !query.is_empty(),
        "缺少搜索关键词"
    );
    let mut results = Vec::new();
    let mut references = Vec::new();
    let notes = vault.list_with_visitor(&filter, |note| {
        if !client.allows(&note.folder) || note.encrypted || results.len() >= limit {
            return;
        }
        match name {
            "list_templates" => {
                results.push(json!({"id":note.id, "title":note.title, "folder":note.folder}))
            }
            "list_tasks" => {
                for task in Document::parse(note).tasks {
                    if args["checked"]
                        .as_bool()
                        .is_none_or(|checked| task.checked == checked)
                    {
                        results.push(json!({"id":note.id, "title":note.title, "task":task}));
                        if results.len() >= limit {
                            break;
                        }
                    }
                }
            }
            "search_notes" => {
                let hit = locate(&note.body, &query);
                results.push(
                    json!({"id":note.id, "title":note.title, "folder":note.folder,
                    "offset":hit.as_ref().map(|range| range.start),
                    "snippet":hit.map(|range|snippet(&note.body,range))}),
                );
            }
            "get_backlinks" => {
                references.push((note.id.clone(), note.title.clone(), Document::parse(note)))
            }
            _ => (),
        }
    })?;
    if name == "get_backlinks" {
        let target = notes
            .iter()
            .find(|note| {
                client.allows(&note.folder)
                    && Some(note.id.as_str()) == args["id"].as_str()
                    && !note.encrypted
            })
            .ok_or_else(|| anyhow::anyhow!("未找到可访问的目标笔记"))?;
        let links =
            crate::knowledge::LinkMap::new(notes.iter().filter(|note| client.allows(&note.folder)));
        for (id, title, document) in references {
            if id != target.id && links.references(&document, &target.id) {
                results.push(json!({"id":id,"title":title}));
                if results.len() >= limit {
                    break;
                }
            }
        }
    }
    Ok(json!(results))
}

fn call_tool(
    vault: &Vault,
    name: &str,
    args: &Value,
    client: &Client,
) -> (Result<Value, (i64, String)>, Option<VaultEvent>) {
    if !client.tool(name) {
        return (tool_err("该工具超出授权范围".into()), None);
    }
    let source = format!("MCP · {}", client.id.chars().take(8).collect::<String>());
    if !args.is_object() {
        return (Err((-32602, "Expected an arguments object".into())), None);
    }
    // Reject the entire edit before applying any fields. Dropping malformed tag
    // elements silently used to replace a note's tag list with an empty one.
    if matches!(name, "create_note" | "update_note") {
        if let Some(tags) = args.get("tags")
            && !tags
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        {
            return (
                tool_err("Expected tags to be an array of strings".into()),
                None,
            );
        }
        if ["title", "body", "content", "folder"]
            .iter()
            .any(|key| args.get(*key).is_some_and(|v| !v.is_string()))
            || args.get("pinned").is_some_and(|v| !v.is_boolean())
            || (name == "create_note" && !args["title"].is_string())
        {
            return (tool_err("Invalid or missing note fields".into()), None);
        }
    }
    match name {
        "search_notes" | "list_tasks" | "get_backlinks" | "list_templates" => {
            let result = match query_knowledge(vault, name, args, client) {
                Ok(data) => tool_ok(data),
                Err(error) => tool_err(error.to_string()),
            };
            (result, None)
        }
        "list_notes" => {
            let mut filter = SearchFilter {
                query: args.get("query").and_then(|v| v.as_str()).map(String::from),
                folder: args
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                tag: args.get("tag").and_then(|v| v.as_str()).map(String::from),
                pinned: args.get("pinned").and_then(|v| v.as_bool()),
                source: args
                    .get("source")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                limit: args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .or(Some(50)),
            };
            if let Some(scope) = &client.scope {
                if filter
                    .folder
                    .as_ref()
                    .is_some_and(|folder| !client.allows(folder))
                {
                    return (tool_err("没有目录权限".into()), None);
                }
                filter.folder.get_or_insert_with(|| scope.clone());
            }
            match vault.list_notes(&filter) {
                Ok(mut list) => {
                    list.retain(|note| client.allows(&note.folder));
                    (tool_ok(json!(list)), None)
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "read_note" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if id.is_empty() {
                return (tool_err("Missing required parameter: id".into()), None);
            }
            match vault.get_note(id) {
                Ok(n) if client.allows(&n.folder) => {
                    (tool_ok(json!(sanitize_note_for_external(n))), None)
                }
                _ => (tool_err("找不到可访问的笔记".into()), None),
            }
        }
        "create_note" => {
            let mut input = CreateNoteInput {
                title: args.get("title").and_then(|v| v.as_str()).map(String::from),
                body: args
                    .get("body")
                    .or_else(|| args.get("content"))
                    .and_then(|v| v.as_str())
                    .map(String::from),
                folder: args
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                pinned: args.get("pinned").and_then(|v| v.as_bool()),
                source: Some("mcp".to_string()),
                tags: args.get("tags").and_then(|v| v.as_array()).map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                }),
            };
            if input.folder.is_none() {
                input.folder = client.scope.clone();
            }
            if !client.allows(
                input
                    .folder
                    .as_deref()
                    .unwrap_or_else(|| vault.default_folder()),
            ) {
                return (tool_err("没有目录权限".into()), None);
            }
            match vault.create_note(input) {
                Ok(n) => {
                    let ev = VaultEvent {
                        kind: "created".to_string(),
                        note_id: Some(n.id.clone()),
                        title: Some(n.title.clone()),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!(n)), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "update_note" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if id.is_empty() {
                return (tool_err("Missing required parameter: id".into()), None);
            }
            let input = UpdateNoteInput {
                title: args.get("title").and_then(|v| v.as_str()).map(String::from),
                body: args
                    .get("body")
                    .or_else(|| args.get("content"))
                    .and_then(|v| v.as_str())
                    .map(String::from),
                append: None,
                folder: args
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                pinned: args.get("pinned").and_then(|v| v.as_bool()),
                tags: args.get("tags").and_then(|v| v.as_array()).map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                }),
            };
            match vault.propose_for(id, input, &source, Some(client)) {
                Ok(id) => (tool_ok(json!({"status":"pending","id":id})), None),
                Err(error) => (tool_err(error.to_string()), None),
            }
        }
        "list_note_history" => {
            let id = args["id"].as_str().unwrap_or_default();
            let result = vault.revisions(id, None).map(|entries| {
                entries
                    .into_iter()
                    .filter(|entry| entry.source != "异常草稿")
                    .map(|entry| json!({"time":entry.time,"source":entry.source}))
                    .collect::<Vec<_>>()
            });
            match result {
                Ok(entries) => (tool_ok(json!(entries)), None),
                Err(_) => (tool_err("找不到可访问的版本记录".into()), None),
            }
        }
        "get_proposal_status" => {
            match vault.review_status(args["id"].as_str().unwrap_or_default()) {
                Ok(status) => (tool_ok(json!({"status":status})), None),
                Err(error) => (tool_err(error.to_string()), None),
            }
        }
        "append_to_note" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                return (tool_err("Missing required parameter: id".into()), None);
            }
            if content.trim().is_empty() {
                return (tool_err("Parameter 'content' cannot be empty".into()), None);
            }
            let input = UpdateNoteInput {
                append: Some(content),
                ..Default::default()
            };
            // Read the authorized destination under the same cross-process lock
            // as the append, so concurrent appends observe one another.
            let Ok(_guard) = vault.write_guard() else {
                return (tool_err("无法锁定笔记库".into()), None);
            };
            let Ok(base) = vault.get_note(id) else {
                return (tool_err("找不到可访问的笔记".into()), None);
            };
            if !client.allows(&base.folder) {
                return (tool_err("找不到可访问的笔记".into()), None);
            }
            match vault.apply_locked(&base.id, input, Some(&base), &source) {
                Ok(n) => {
                    let ev = VaultEvent {
                        kind: "updated".to_string(),
                        note_id: Some(n.id.clone()),
                        title: Some(n.title.clone()),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!(sanitize_note_for_external(n))), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "delete_note" | "delete_folder" | "delete_tag" => {
            (tool_err("外部删除已禁用，请在 MyNote 中操作".into()), None)
        }
        "list_trash" => match vault.list_trash() {
            Ok(list) => (tool_ok(json!(list)), None),
            Err(e) => (tool_err(e.to_string()), None),
        },
        "restore_note" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if id.is_empty() {
                return (tool_err("Missing required parameter: id".into()), None);
            }
            match vault.restore_note(id) {
                Ok(n) => {
                    let ev = VaultEvent {
                        kind: "created".to_string(),
                        note_id: Some(n.id.clone()),
                        title: Some(n.title.clone()),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!(sanitize_note_for_external(n))), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "list_folders" => match vault.list_folders() {
            Ok(list) => (tool_ok(json!(list)), None),
            Err(e) => (tool_err(e.to_string()), None),
        },
        "create_folder" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match vault.create_folder(path) {
                Ok(f) => {
                    let ev = VaultEvent {
                        kind: "folders_changed".to_string(),
                        note_id: None,
                        title: Some(f.path.clone()),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!(f)), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "rename_folder" => {
            let old_path = args
                .get("old_path")
                .or_else(|| args.get("oldPath"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let new_path = args
                .get("new_path")
                .or_else(|| args.get("newPath"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match vault.rename_folder(old_path, new_path) {
                Ok(new_p) => {
                    let ev = VaultEvent {
                        kind: "folders_changed".to_string(),
                        note_id: None,
                        title: Some(new_p.clone()),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!({ "path": new_p })), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "list_tags" => match vault.list_tags() {
            Ok(list) => (tool_ok(json!(list)), None),
            Err(e) => (tool_err(e.to_string()), None),
        },
        "rename_tag" => {
            let old_tag = args
                .get("old_tag")
                .or_else(|| args.get("oldTag"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let new_tag = args
                .get("new_tag")
                .or_else(|| args.get("newTag"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match vault.rename_tag(old_tag, new_tag) {
                Ok(updated) => {
                    let ev = VaultEvent {
                        kind: "updated".to_string(),
                        note_id: None,
                        title: Some(format!("#{} -> #{}", old_tag, new_tag)),
                        source: Some("mcp".to_string()),
                    };
                    (tool_ok(json!({ "updatedNotes": updated })), Some(ev))
                }
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        "get_vault_info" => {
            let info = (|| -> anyhow::Result<Value> {
                let notes = vault.list_notes(&SearchFilter::default())?;
                let encrypted_count = notes.iter().filter(|n| n.encrypted).count();
                let trash = vault.list_trash()?;
                let folders = vault.list_folders()?;
                let tag_count = notes
                    .iter()
                    .flat_map(|note| &note.tags)
                    .collect::<std::collections::HashSet<_>>()
                    .len();
                Ok(json!({
                    "vaultPath": vault.root().to_string_lossy(),
                    "noteCount": notes.len(),
                    "encryptedCount": encrypted_count,
                    "trashCount": trash.len(),
                    "folderCount": folders.len(),
                    "tagCount": tag_count
                }))
            })();
            match info {
                Ok(v) => (tool_ok(v), None),
                Err(e) => (tool_err(e.to_string()), None),
            }
        }
        _ => (Err((-32602, format!("Unknown tool: {}", name))), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn invalid_batches_and_tag_edits_never_partially_apply() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path().to_owned()).unwrap();
        let note = vault
            .create_note(CreateNoteInput {
                title: Some("保持不变".into()),
                tags: Some(vec!["原标签".into()]),
                ..Default::default()
            })
            .unwrap();
        let token = vault.grant_mcp("HTTP", None).unwrap();
        let mut request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"update_note","arguments":{"id":note.id, "title":"已改", "tags":[1]}}});
        let (response, events) = handle_mcp_payload(&vault, &request, &token).unwrap();
        assert_eq!(response.unwrap()["result"]["isError"], true);
        assert!(events.is_empty());
        request["params"]["arguments"]["tags"] = json!([]);
        let oversized = Value::Array(vec![request.clone(); 101]);
        for invalid in [oversized, {
            request["jsonrpc"] = json!("1.0");
            request
        }] {
            let (response, events) = handle_mcp_payload(&vault, &invalid, &token).unwrap();
            assert_eq!(response.unwrap()["error"]["code"], -32600);
            assert!(events.is_empty());
        }
        let fresh = vault.get_note(&note.id).unwrap();
        assert_eq!(fresh.title, note.title);
        assert_eq!(fresh.tags, note.tags);
    }

    #[test]
    fn client_scope_is_enforced_on_batch_resources_writes_and_reopen() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let private = vault.create_note(CreateNoteInput {
            folder: Some("工作外".into()),
            title: Some("绝密内容".into()),
            body: Some("绝密正文".into()),
            ..Default::default()
        })?;
        let allowed = vault.create_note(CreateNoteInput {
            folder: Some("工作/项目".into()),
            title: Some("项目进度".into()),
            ..Default::default()
        })?;
        let token = vault.grant_mcp("Stdio", Some("工作".into()))?;
        let second = vault.grant_mcp("HTTP", None)?;
        let client = vault.authorize_mcp(&token)?;
        let tool = |name: &str, args: Value| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        let batch = json!([
            {"jsonrpc":"2.0","id":2,"method":"resources/list"},
            {"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":private.id}},
            tool("list_notes",json!({})),
            tool("read_note",json!({"id":private.id})),
            tool("append_to_note",json!({"id":private.id,"content":"denied"})),
            tool("update_note",json!({"id":allowed.id,"folder":"工作/../工作外"})),
            tool("create_note",json!({"title":"denied","folder":"工作外"})),
            tool("search_notes",json!({"query":"绝密"})),
            tool("delete_note",json!({"id":allowed.id})),
            tool("append_to_note",json!({"id":allowed.id,"content":"ok"}))
        ]);
        let offline = Vault::open(dir.path().into())?;
        let (response, events) = handle_mcp_payload(&offline, &batch, &token)?;
        let response = response.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].note_id.as_deref(), Some(allowed.id.as_str()));
        assert!(response.to_string().contains("项目进度"));
        assert!(!response.to_string().contains("绝密"));
        assert!(vault.pending_reviews()?.is_empty());
        assert_eq!(vault.get_note(&private.id)?.body.trim(), "绝密正文");
        vault.revoke_mcp(&client.id)?;
        assert!(handle_mcp_payload(&offline, &batch, &token).is_err());
        assert!(offline.authorize_mcp(&second).is_ok());
        Ok(())
    }

    #[test]
    fn skill_lists_every_mcp_tool() {
        let skill = include_str!("../../../skills/mynote/SKILL.md");
        for definition in tool_definitions().as_array().unwrap() {
            let name = definition["name"].as_str().unwrap();
            assert!(skill.contains(&format!("{name}(")), "{name} is missing");
        }
        assert!(!skill.contains("0.0.0.0"));
    }

    fn temp_vault(tag: &str) -> (Vault, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("mynote_mcp_test_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vault = Vault::open(dir.clone()).unwrap();
        (vault, dir)
    }

    #[test]
    fn test_mcp_encrypted_note_protection_and_batch() {
        let (vault, dir) = temp_vault("enc");
        let created = vault
            .create_note(CreateNoteInput {
                title: Some("私密测试".into()),
                body: Some("机密内容12345".into()),
                ..Default::default()
            })
            .unwrap();
        vault.encrypt_note(&created.id, "pass123").unwrap();

        // 1. read_note must never leak raw ciphertext or plaintext
        let read_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "read_note", "arguments": { "id": created.id } }
        });
        let token = vault.grant_mcp("HTTP", None).unwrap();
        let (resp, _) = handle_mcp_payload(&vault, &read_req, &token).unwrap();
        let text = resp.unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!text.contains("mynote-encrypted"));
        assert!(!text.contains("机密内容12345"));
        assert!(text.contains("已加密笔记"));

        // 2. update_note body must be rejected for encrypted note
        let upd_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "update_note", "arguments": { "id": created.id, "body": "overwrite" } }
        });
        let (resp2, _) = handle_mcp_payload(&vault, &upd_req, &token).unwrap();
        assert_eq!(resp2.unwrap()["result"]["isError"], true);

        // 3. batch payload support
        let batch = json!([
            { "jsonrpc": "2.0", "id": 10, "method": "ping" },
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 11, "method": "tools/list" }
        ]);
        let (batch_resp, _) = handle_mcp_payload(&vault, &batch, &token).unwrap();
        let arr = batch_resp.unwrap();
        assert_eq!(arr.as_array().unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
