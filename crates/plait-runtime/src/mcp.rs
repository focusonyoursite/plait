//! Generic stdio JSON-RPC 2.0 MCP server for any `DomainKernel`.

use plait_kernel::{DomainKernel, ExportOpts, Session};
use plait_lang::eval_script;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

pub fn tools_schema<K: DomainKernel>(kernel: &K) -> Value {
    json!([
        {
            "name": "eval",
            "description": format!("Run transactional code; returns compact invariants diff.\n{}", kernel.spec()),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string" },
                    "strict": { "type": "boolean" }
                },
                "required": ["code"]
            }
        },
        {
            "name": "inspect",
            "description": "Session invariants, or domain spec if topic set.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": { "type": "string" }
                }
            }
        },
        {
            "name": "tx",
            "description": "CoW snapshot: checkpoint|rollback|undo|reset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["checkpoint", "rollback", "undo", "reset"] },
                    "tag": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "export",
            "description": "Export session item or bundle to file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "target": { "type": "string" },
                    "bundle": { "type": "boolean" },
                    "size": { "type": "integer" }
                },
                "required": ["path"]
            }
        }
    ])
}

pub fn handle_tool_call<K: DomainKernel>(
    kernel: &K,
    session: &mut Session<K::Item>,
    name: &str,
    args: &Value,
) -> (bool, String) {
    match name {
        "eval" => {
            let Some(code) = args.get("code").and_then(|v| v.as_str()) else {
                return (true, "ERR: missing 'code' string".into());
            };
            session.strict_mode = args.get("strict").and_then(|v| v.as_bool()).unwrap_or(true);
            let t0 = Instant::now();
            match eval_script(kernel, session, code) {
                Ok(obs) => {
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    (false, obs.text.replace("[0.00ms]", &format!("[{ms:.2}ms]")))
                }
                Err(e) => (true, format!("ERR: {e}")),
            }
        }
        "inspect" => {
            if let Some(topic) = args.get("topic").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                match kernel.spec_topic(topic) {
                    Ok(s) => (false, s.to_string()),
                    Err(e) => (true, format!("ERR: {e}")),
                }
            } else {
                (false, session.observe(0.0, None).text)
            }
        }
        "tx" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("default");
            let res: Result<String, String> = match action {
                "checkpoint" => {
                    session.checkpoint(tag);
                    Ok(format!(
                        "OK checkpoint '{tag}' saved (items={})",
                        session.item_names().len()
                    ))
                }
                "rollback" => session
                    .rollback(tag)
                    .map(|_| format!("OK rolled back to '{tag}'\n{}", session.observe(0.0, None).text))
                    .map_err(|e| e.to_string()),
                "undo" => session
                    .undo()
                    .map(|_| format!("OK undo\n{}", session.observe(0.0, None).text))
                    .map_err(|e| e.to_string()),
                "reset" => {
                    session.reset();
                    Ok("OK session reset".into())
                }
                other => Err(format!("unknown tx action '{other}'")),
            };
            match res {
                Ok(msg) => (false, msg),
                Err(e) => (true, format!("ERR: {e}")),
            }
        }
        "export" => {
            let Some(p) = args.get("path").and_then(|v| v.as_str()) else {
                return (true, "ERR: missing 'path'".into());
            };
            let target = args.get("target").and_then(|v| v.as_str());
            let bundle = args.get("bundle").and_then(|v| v.as_bool()).unwrap_or(false);
            let size = args.get("size").and_then(|v| v.as_u64()).unwrap_or(512) as usize;
            let path = PathBuf::from(p);
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let opts = ExportOpts { size, bundle };
            match kernel.export_bytes(session, &ext, target, &opts) {
                Ok(bytes) => match std::fs::write(&path, &bytes) {
                    Ok(()) => (false, format!("OK exported '{p}' ({} bytes)", bytes.len())),
                    Err(e) => (true, format!("ERR: {e}")),
                },
                Err(e) => (true, format!("ERR: {e}")),
            }
        }
        other => (true, format!("ERR: unknown tool '{other}'")),
    }
}

pub fn handle_jsonrpc_line<K: DomainKernel>(
    kernel: &K,
    session: &mut Session<K::Item>,
    trimmed: &str,
) -> Option<Value> {
    let req: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }));
        }
    };
    if !req.is_object() {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32600, "message": "invalid request: expected JSON object" }
        }));
    }

    let id = req.get("id").cloned()?;
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": kernel.name(), "version": env!("CARGO_PKG_VERSION") }
            }
        }),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tools_schema(kernel) }
        }),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (is_err, text) = handle_tool_call(kernel, session, name, &args);
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_err
                }
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {method}") }
        }),
    };
    Some(resp)
}

pub fn run_mcp<K: DomainKernel>(kernel: &K) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut session = Session::new();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(kernel, &mut session, trimmed) {
            let _ = writeln!(out, "{resp}");
            let _ = out.flush();
        }
    }
}
