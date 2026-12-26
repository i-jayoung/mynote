mod cloud;
use mynote_core::{AppConfig, Vault, handle_mcp_payload};
use serde_json::Value;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

fn resolve_vault_path() -> anyhow::Result<(PathBuf, bool)> {
    let args: Vec<String> = std::env::args().collect();
    let require_secure = args.iter().any(|arg| arg == "--secure");
    for i in 0..args.len() {
        if args[i] == "--vault" || args[i] == "-v" {
            let path = args
                .get(i + 1)
                .filter(|p| !p.trim().is_empty() && !p.starts_with("--"))
                .ok_or_else(|| anyhow::anyhow!("Missing vault directory"))?;
            return Ok((PathBuf::from(path), require_secure));
        }
    }
    if let Ok(env_path) = std::env::var("MYNOTE_VAULT")
        && !env_path.trim().is_empty()
    {
        return Ok((PathBuf::from(env_path), require_secure));
    }
    let cfg = AppConfig::load()?;
    anyhow::ensure!(cfg.local_path.is_none(), "请重新配置云端 MCP，使用 --cloud");
    Ok((cfg.vault_path, require_secure || cfg.secure))
}

fn main() {
    if let Some(mode) = std::env::args()
        .nth(1)
        .filter(|s| matches!(s.as_str(), "--cloud" | "--capture"))
    {
        if let Err(e) = cloud::run(mode == "--capture") {
            eprintln!("mynote-mcp: {e}");
            std::process::exit(1);
        }
        return;
    }
    let (vault_path, require_secure) = resolve_vault_path().unwrap_or_else(|e| {
        eprintln!("mynote-mcp: {e}");
        std::process::exit(1)
    });
    let token = std::env::var("MYNOTE_MCP_TOKEN").unwrap_or_default();
    if token.is_empty() || !vault_path.is_dir() {
        eprintln!("mynote-mcp: 请在 MyNote 的 AI 与 MCP 设置中重新授权");
        std::process::exit(1);
    }
    let secure = require_secure || mynote_core::secure_vault::is_secure(&vault_path);
    if secure {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap();
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req = match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    println!(
                        "{}",
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": Value::Null,
                            "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                        })
                    );
                    continue;
                }
            };
            let response = (|| -> anyhow::Result<Option<Value>> {
                let cfg = AppConfig::load()?;
                anyhow::ensure!(cfg.local_api(), "API disabled");
                anyhow::ensure!(
                    cfg.vault_path.canonicalize()? == vault_path.canonicalize()?,
                    "VAULT_LOCKED"
                );
                let id = mynote_core::secure_vault::header(&vault_path)?.id;
                let r = client
                    .post(format!("http://127.0.0.1:{}/mcp", cfg.api_port))
                    .bearer_auth(&token)
                    .header("X-MyNote-Vault", id)
                    .json(&req)
                    .send()?;
                if r.status().as_u16() == 423 {
                    anyhow::bail!("VAULT_LOCKED")
                }
                if r.status().as_u16() == 401 {
                    anyhow::bail!("UNAUTHORIZED")
                }
                if r.status().as_u16() == 202 {
                    return Ok(None);
                }
                Ok(Some(r.error_for_status()?.json()?))
            })();
            match response {
                Ok(Some(v)) => println!("{v}"),
                Ok(None) => (),
                Err(e) => {
                    let msg = match e.to_string().as_str() {
                        "VAULT_LOCKED" => "VAULT_LOCKED",
                        "UNAUTHORIZED" => {
                            "客户端未授权或授权已撤销，请在 MyNote 的 AI 与 MCP 设置中重新授权"
                        }
                        _ => "MyNote desktop unavailable or API disabled",
                    };
                    if let Some(arr) = req.as_array() {
                        let errs: Vec<Value> = arr
                            .iter()
                            .filter_map(|item| {
                                item.get("id").map(|id| {
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "error": { "code": -32001, "message": msg }
                                    })
                                })
                            })
                            .collect();
                        if !errs.is_empty() {
                            println!("{}", Value::Array(errs));
                        }
                    } else if let Some(id) = req.get("id") {
                        println!(
                            "{}",
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": { "code": -32001, "message": msg }
                            })
                        );
                    }
                }
            }
        }
        return;
    }
    let vault = match Vault::open_existing_plain(vault_path.clone()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "mynote-mcp: failed to open vault {}: {}",
                vault_path.display(),
                e
            );
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                let _ = writeln!(stdout, "{}", err);
                let _ = stdout.flush();
                continue;
            }
        };

        let Ok((resp_opt, _events)) = handle_mcp_payload(&vault, &req, &token) else {
            eprintln!("mynote-mcp: 客户端未授权或授权已撤销");
            break;
        };
        if let Some(resp) = resp_opt {
            let _ = writeln!(stdout, "{}", resp);
            let _ = stdout.flush();
        }
    }
}
