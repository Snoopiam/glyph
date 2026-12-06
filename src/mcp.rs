//! Client side of the Glyph bridge plus the MCP server. App-free: built into both `glyph.exe`
//! (`glyph --mcp`, `--run`, `--uri`) and the small standalone `glyph-mcp.exe`.
//! Bridge protocol: JSON-RPC 2.0, one message per line, over 127.0.0.1 only. The running app
//! writes its port and a fresh secret token to %APPDATA%\Glyph\bridge.json; every request
//! carries it as `params.auth`.
use crate::registry::{schema, Cmd, ACTIONS};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

pub const PORT: u16 = 47811;
pub const RPC_METHOD: &str = "glyph.run";

pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("Glyph")
}

pub fn info_path() -> PathBuf {
    data_dir().join("bridge.json")
}

/// `params.source` says where a request came from. Only "link" (a `glyph://` link or Explorer's
/// "Edit with Glyph", which any web page or file can start) changes anything: those always ask
/// before changing Windows, even when assistants are allowed to apply changes.
pub const SOURCE_LINK: &str = "link";

pub fn rpc_request(id: u64, token: &str, cmd: &Cmd, link: bool) -> Value {
    let mut params = json!({"auth": token, "code": cmd.code, "args": cmd.args});
    if link {
        params["source"] = json!(SOURCE_LINK);
    }
    json!({"jsonrpc": "2.0", "id": id, "method": RPC_METHOD, "params": params})
}

/// Send one action to a bridge. Outer Err = can't reach it; inner = the action's own result.
pub fn send_at(addr: SocketAddr, token: &str, cmd: &Cmd, link: bool) -> Result<Result<Value, String>, String> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).map_err(|_| "Glyph isn't running")?;
    s.set_read_timeout(Some(Duration::from_secs(320))).ok();
    writeln!(s, "{}", rpc_request(1, token, cmd, link)).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "No answer from Glyph")?;
    Ok(match v.get("result") {
        Some(r) => Ok(r.clone()),
        None => Err(v["error"]["message"].as_str().unwrap_or("Failed").to_string()),
    })
}

pub fn call(cmd: &Cmd) -> Result<Result<Value, String>, String> {
    send(cmd, false)
}

/// Like [`call`], for a `glyph://` link or "Edit with Glyph": the app always asks before it
/// changes anything.
#[allow(dead_code)] // glyph-mcp.exe shares this file but never opens links
pub fn call_link(cmd: &Cmd) -> Result<Result<Value, String>, String> {
    send(cmd, true)
}

fn send(cmd: &Cmd, link: bool) -> Result<Result<Value, String>, String> {
    let info: Value = std::fs::read_to_string(info_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).ok_or("Glyph isn't running")?;
    let port = info["port"].as_u64().unwrap_or(PORT as u64) as u16;
    send_at(SocketAddr::from(([127, 0, 0, 1], port)), info["token"].as_str().unwrap_or(""), cmd, link)
}

/// The desktop app: ourselves, or glyph.exe beside glyph-mcp.exe.
pub fn app_exe() -> PathBuf {
    let me = std::env::current_exe().unwrap_or_default();
    if me.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("glyph-mcp")) {
        me.with_file_name("glyph.exe")
    } else {
        me
    }
}

/// Call, starting the app first if it isn't open yet.
fn call_or_launch(cmd: &Cmd) -> Result<Value, String> {
    match call(cmd) {
        Ok(r) => r,
        Err(_) => {
            use std::process::Stdio;
            // detach from our stdio, or the MCP client never sees our output pipe close
            std::process::Command::new(app_exe()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("Couldn't start Glyph: {e}"))?;
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(500));
                if let Ok(r) = call(cmd) {
                    return r;
                }
            }
            Err("Started Glyph but it didn't answer".into())
        }
    }
}

pub fn tool_name(code: &str) -> String {
    code.replace('.', "_")
}

pub fn tools() -> Value {
    Value::Array(
        ACTIONS
            .iter()
            .map(|d| {
                let mut text = d.title.to_string();
                if d.mutating {
                    text += ". Changes Windows icons/files: the user confirms in Glyph unless they allowed assistants to apply changes. Pass preview_only=true first to see exactly what would change.";
                }
                json!({"name": tool_name(d.code), "description": text, "inputSchema": schema(d), "annotations": {"readOnlyHint": !d.mutating, "destructiveHint": d.mutating}})
            })
            .collect(),
    )
}

fn call_tool(params: &Value, send: impl Fn(&Cmd) -> Result<Value, String>) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let Some(d) = ACTIONS.iter().find(|d| tool_name(d.code) == name) else {
        return json!({"isError": true, "content": [{"type": "text", "text": format!("Unknown tool {name}")}]});
    };
    match Cmd::from_json(d.code, &params["arguments"]).and_then(|c| send(&c)) {
        Ok(v) if v.get("png_base64").is_some() => json!({"content": [
            {"type": "image", "data": v["png_base64"], "mimeType": "image/png"},
            {"type": "text", "text": format!("Artboard {} ({}), {}x{} px", v["artboard"], v["name"].as_str().unwrap_or(""), v["width"], v["height"])}
        ]}),
        Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]}),
        Err(e) => json!({"isError": true, "content": [{"type": "text", "text": e}]}),
    }
}

/// One MCP JSON-RPC message in, maybe one reply out.
pub fn handle_mcp(msg: &Value, send: impl Fn(&Cmd) -> Result<Value, String>) -> Option<Value> {
    let id = msg.get("id")?.clone(); // notifications need no reply
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => Some(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "glyph", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Controls Glyph — Icon Studio & Customizer for Windows on this PC. Start with state_summary or targets_list to find ids. Design icons with editor_load (several ids separated by |), editor_stylize (scope=selected styles them all), editor_preview; then editor_apply or icon_apply. Anything that changes Windows takes preview_only=true to show the change first, and the user confirms it inside Glyph."
        })),
        "tools/list" => Some(json!({"tools": tools()})),
        "tools/call" => Some(call_tool(&msg["params"], send)),
        "ping" => Some(json!({})),
        _ => None,
    };
    Some(match result {
        Some(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        None => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {method}")}}),
    })
}

/// MCP server over stdio (newline-delimited JSON-RPC 2.0).
pub fn mcp_main() -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(reply) = handle_mcp(&msg, call_or_launch) {
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    0
}

/// MCP client config (Claude Desktop `claude_desktop_config.json`, Cursor `mcp.json`: same shape).
/// Points at glyph-mcp.exe when it sits beside the app, else at `glyph.exe --mcp`.
pub fn mcp_config() -> String {
    let app = app_exe();
    let mcp = app.with_file_name("glyph-mcp.exe");
    let server = if mcp.exists() { json!({"command": mcp.display().to_string(), "args": []}) } else { json!({"command": app.display().to_string(), "args": ["--mcp"]}) };
    serde_json::to_string_pretty(&json!({"mcpServers": {"glyph": server}})).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_tools_have_valid_names_and_typed_schemas() {
        let t = tools();
        let names: Vec<&str> = t.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        for n in &names {
            assert!(n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{n}");
        }
        for want in ["nav_open", "targets_list", "editor_load", "editor_stylize", "editor_export", "icon_apply", "icon_restore", "folder_live_set", "profile_apply", "state_summary"] {
            assert!(names.contains(&want), "missing tool {want}");
        }
        let st = t.as_array().unwrap().iter().find(|x| x["name"] == "editor_stylize").unwrap();
        assert_eq!(st["inputSchema"]["properties"]["scope"]["enum"], json!(["focused", "selected", "all"]));
        assert_eq!(st["inputSchema"]["properties"]["strength"]["type"], "number");
        let ap = t.as_array().unwrap().iter().find(|x| x["name"] == "icon_apply").unwrap();
        assert_eq!(ap["inputSchema"]["properties"]["preview_only"]["type"], "boolean");
    }

    #[test]
    fn mcp_messages_route_to_actions() {
        let init = handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}), |_| unreachable!()).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "glyph");
        assert!(handle_mcp(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), |_| unreachable!()).is_none());
        let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "icon_restore", "arguments": {"id": "ft:.pdf", "preview_only": true}}});
        let r = handle_mcp(&call, |c| {
            assert_eq!(c.code, "icon.restore");
            assert!(c.flag("dry_run") && !c.needs_confirm(), "preview_only must never need confirmation");
            Ok(json!({"dry_run": true}))
        })
        .unwrap();
        assert!(r["result"]["isError"].is_null());
    }
}
