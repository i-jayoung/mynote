use anyhow::{Context, Result, ensure};
use mynote_core::{
    CreateNoteInput,
    key_manager::capture::{ENDPOINT, Writer},
};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn deliver(client: &Client, writer: &Writer, args: Value, mcp: bool) -> Result<Value> {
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
        .post(ENDPOINT)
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
    Ok(json!({"id":item.id,"status":receipt["status"]}))
}

fn rpc(req: &Value, client: &Client, writer: &Writer) -> Option<Value> {
    let id = req.get("id")?;
    let error = |code: i32, msg: &str| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}))
    };
    if req["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
        return error(-32600, "Invalid request");
    }
    let params = &req["params"];
    let out = match req["method"].as_str()? {
        "initialize" => {
            json!({"capabilities":{"tools":{}},"serverInfo":{"name":"mynote-cloud","version":env!("CARGO_PKG_VERSION")},
            "protocolVersion":params["protocolVersion"].as_str().filter(|s|matches!(*s,"2025-03-26"|"2025-06-18"|"2025-11-25")).unwrap_or("2024-11-05")})
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools":[{"name":"create_note","description":"Encrypt and queue a new Markdown note. It appears after desktop sync. No read or update access.",
            "inputSchema":{"type":"object","properties":{"title":{"type":"string"},"body":{"type":"string"},"tags":{"type":"array","items":{"type":"string"}},"folder":{"type":"string"},"pinned":{"type":"boolean"}},"additionalProperties":false}}]})
        }
        "tools/call" if params["name"] == "create_note" => {
            match deliver(client, writer, params["arguments"].clone(), true) {
                Ok(receipt) => json!({"content":[{"type":"text","text":receipt.to_string()}]}),
                Err(e) => json!({"isError":true,"content":[{"type":"text","text":e.to_string()}]}),
            }
        }
        "tools/call" => return error(-32602, "Cloud mode only supports create_note"),
        _ => return error(-32601, "Method not found"),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":out}))
}
pub fn run(single: bool) -> Result<()> {
    let writer = Writer::parse(
        &std::env::var("MYNOTE_CLOUD_KEY")
            .context("缺少 MYNOTE_CLOUD_KEY，请从账号的云端 API 设置复制")?,
    )?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(25))
        .build()?;
    let mut input = io::stdin().lock();
    if single {
        let mut data = Vec::new();
        input.take(1048577).read_to_end(&mut data)?;
        ensure!(data.len() <= 1048576, "输入过大");
        let args =
            serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("请输入一条 UTF-8 JSON"))?;
        println!("{}", deliver(&client, &writer, args, false)?);
        return Ok(());
    }
    loop {
        let mut line = String::new();
        if input.by_ref().take(1048577).read_line(&mut line)? == 0 {
            break;
        }
        ensure!(line.len() <= 1048576, "输入过大");
        let out = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(items)) => {
                let replies = items
                    .iter()
                    .filter_map(|r| rpc(r, &client, &writer))
                    .collect::<Vec<_>>();
                if replies.is_empty() {
                    continue;
                }
                Value::Array(replies)
            }
            Ok(req) => match rpc(&req, &client, &writer) {
                Some(reply) => reply,
                None => continue,
            },
            Err(_) => {
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
            }
        };
        println!("{out}");
        io::stdout().flush()?;
    }
    Ok(())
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
        rpc(
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"name":"read_note"}}),
            &client,
            &writer,
        )
        .unwrap()
    };
    let reply = call("tools/list");
    assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["tools"][0]["name"], "create_note");
    assert_eq!(call("tools/call")["error"]["code"], -32602);
    assert!(deliver(&client, &writer, json!({"append":"abc"}), false).is_err());
    Ok(())
}
