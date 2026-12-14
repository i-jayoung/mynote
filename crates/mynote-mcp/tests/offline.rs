use mynote_core::{CreateNoteInput, Vault};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn offline_client_rechecks_live_grant_and_preserves_concurrent_appends() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let vault = Vault::open(temp.path().into())?;
    let note = vault.create_note(CreateNoteInput {
        title: Some("进度".into()),
        folder: Some("工作".into()),
        body: Some("起点".into()),
        ..Default::default()
    })?;
    let token = vault.grant_mcp("Stdio", Some("工作".into()))?;
    let client = vault.authorize_mcp(&token)?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_mynote-mcp"))
        .arg("--vault")
        .arg(temp.path())
        .env("MYNOTE_MCP_TOKEN", token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let call = |name: &str, args: Value| {
        json!({
            "jsonrpc": "2.0", "method": "tools/call", "id": 1,
            "params": { "name":name, "arguments":args }
        })
    };
    let append = call(
        "append_to_note",
        json!({"id":note.id, "content":"来自客户端"}),
    );
    writeln!(stdin, "{append}")?;
    vault.update_note(
        &note.id,
        mynote_core::UpdateNoteInput {
            append: Some("来自桌面".into()),
            ..Default::default()
        },
    )?;
    let response: Value = serde_json::from_str(&lines.next().unwrap()?)?;
    assert!(response["result"]["isError"] != true);
    let saved = vault.get_note(&note.id)?;
    assert!(saved.body.contains("来自客户端") && saved.body.contains("来自桌面"));

    let replace = call("update_note", json!({"id":note.id, "body":"待审文本"}));
    writeln!(stdin, "{replace}")?;
    let _ = lines.next().unwrap()?;
    assert_eq!(vault.pending_reviews()?.len(), 1);
    assert_eq!(vault.get_note(&note.id)?.body, saved.body);

    vault.revoke_mcp(&client.id)?;
    writeln!(stdin, "{append}")?;
    drop(stdin);
    let output = child.wait_with_output()?;
    assert!(lines.next().is_none());
    assert!(String::from_utf8_lossy(&output.stderr).contains("撤销"));
    assert_eq!(vault.get_note(&note.id)?.body, saved.body);
    Ok(())
}
