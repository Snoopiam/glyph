//! The app's side of the local bridge: a JSON-RPC 2.0 listener on 127.0.0.1 only. Requests carry
//! the secret token from %APPDATA%\Glyph\bridge.json (readable only by this Windows user) and
//! are handed to the UI thread, which runs them through [`App::run`](crate::app::App) — with the
//! Allow/Deny prompt for anything that changes Windows. Clients live in mcp.rs.
use crate::registry::Cmd;
use crate::state;
use eframe::egui;
pub use crate::mcp::{call, mcp_config, mcp_main, PORT};
use serde_json::{json, Value};
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

pub struct Request {
    pub cmd: Cmd,
    pub reply: Sender<Result<Value, String>>,
}

fn new_token() -> String {
    // RandomState is seeded from the OS RNG per process.
    let mut s = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i ^ state::now() ^ std::process::id() as u64);
        s += &format!("{:016x}", h.finish());
    }
    s
}

/// Start listening. Returns None when another copy of the app already owns the port.
pub fn serve(ctx: egui::Context) -> Option<Receiver<Request>> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).ok()?;
    let token = new_token();
    let _ = std::fs::create_dir_all(state::data_dir());
    std::fs::write(crate::mcp::info_path(), json!({"port": PORT, "token": token, "protocol": "jsonrpc-2.0", "method": crate::mcp::RPC_METHOD}).to_string()).ok()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || accept(listener, tx, token, ctx));
    Some(rx)
}

fn accept(listener: TcpListener, tx: Sender<Request>, token: String, ctx: egui::Context) {
    for stream in listener.incoming().flatten() {
        let (tx, token, ctx) = (tx.clone(), token.clone(), ctx.clone());
        std::thread::spawn(move || handle(stream, &tx, &token, &ctx));
    }
}

fn handle(stream: TcpStream, tx: &Sender<Request>, token: &str, ctx: &egui::Context) {
    let Ok(mut out) = stream.try_clone() else { return };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        let mut id = Value::Null;
        let reply: Result<Value, (i64, String)> = (|| {
            let v: Value = serde_json::from_str(&line).map_err(|e| (-32700, format!("Parse error: {e}")))?;
            id = v["id"].clone();
            if v["method"].as_str() != Some(crate::mcp::RPC_METHOD) {
                return Err((-32601, format!("Method not found (use {})", crate::mcp::RPC_METHOD)));
            }
            let p = &v["params"];
            if p["auth"].as_str() != Some(token) {
                return Err((-32001, "Wrong or missing token".into()));
            }
            let cmd = Cmd::from_json(p["code"].as_str().unwrap_or(""), &p["args"]).map_err(|e| (-32602, e))?;
            let (rtx, rrx) = channel();
            tx.send(Request { cmd, reply: rtx }).map_err(|_| (-32000, "Glyph is closing".to_string()))?;
            ctx.request_repaint();
            // shortcut: a minimized window may not repaint, so requests can wait until it's shown; fine for an interactive app.
            rrx.recv_timeout(Duration::from_secs(300)).map_err(|_| (-32000, "Timed out waiting for Glyph (is a confirmation waiting?)".to_string()))?.map_err(|e| (-32000, e))
        })();
        let msg = match reply {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        };
        if writeln!(out, "{msg}").is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::call_at;

    #[test]
    fn bridge_rejects_wrong_token_and_runs_valid_requests() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || accept(listener, tx, "s3cret".into(), egui::Context::default()));
        // a fake UI thread answering requests
        std::thread::spawn(move || {
            while let Ok(r) = rx.recv() {
                let _ = r.reply.send(if r.cmd.code == "state.summary" { Ok(json!({"ok": r.cmd.code})) } else { Err("nope".into()) });
            }
        });
        let bad = call_at(addr, "guess", &Cmd::new("state.summary")).unwrap();
        assert!(bad.unwrap_err().contains("token"));
        let good = call_at(addr, "s3cret", &Cmd::new("state.summary")).unwrap().unwrap();
        assert_eq!(good["ok"], "state.summary");
        let alias = call_at(addr, "s3cret", &Cmd::new("icon.reset")).unwrap();
        assert_eq!(alias.unwrap_err(), "nope", "action errors come back as JSON-RPC errors");
    }
}
