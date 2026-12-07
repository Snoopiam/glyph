//! The app's side of the local bridge: a JSON-RPC 2.0 listener on 127.0.0.1 only. Requests carry
//! the secret token from %APPDATA%\Glyph\bridge.json (readable only by this Windows user) and
//! are handed to the UI thread, which runs them through [`App::run`](crate::app::App) — with the
//! Allow/Deny prompt for anything that changes Windows. Clients live in mcp.rs.
pub use crate::mcp::{call, call_link, mcp_config, mcp_main, PORT};
use crate::registry::Cmd;
use crate::state;
use eframe::egui;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Connections served at once; more get a "busy" error and are closed (a local process flooding
/// the port can't pile up threads).
const MAX_CLIENTS: usize = 8;
/// Largest request line (one JSON-RPC message) accepted.
const MAX_LINE: u64 = 1024 * 1024;
/// A client that sends nothing for this long is dropped; a reply that can't be written in this
/// long ends the connection.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Request {
    pub cmd: Cmd,
    /// From a `glyph://` link or "Edit with Glyph": always confirmed before changing Windows.
    pub link: bool,
    pub reply: Sender<Result<Value, String>>,
}

/// 32 bytes from the system CSPRNG (BCryptGenRandom), hex: the bridge's shared secret.
fn new_token() -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut buf = [0u8; 32];
    let ok = unsafe { BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok();
    assert!(ok, "the system random number generator failed"); // never ship a guessable token
    buf.iter().map(|b| format!("{b:02x}")).collect()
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
    let active = Arc::new(AtomicUsize::new(0));
    for mut stream in listener.incoming().flatten() {
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            active.fetch_sub(1, Ordering::SeqCst);
            let _ = writeln!(stream, "{}", json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": "Glyph is busy (too many connections)"}}));
            continue; // dropping the stream closes it
        }
        let (tx, token, ctx, active) = (tx.clone(), token.clone(), ctx.clone(), active.clone());
        std::thread::spawn(move || {
            handle(stream, &tx, &token, &ctx);
            active.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// One request line of at most `MAX_LINE` bytes. None at end of stream, on a timeout, or when the
/// line is too long (the connection is then closed after an error).
fn read_line(r: &mut impl BufRead) -> Option<Result<String, ()>> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(MAX_LINE + 1).read_until(b'\n', &mut buf).ok()?;
    if n == 0 {
        return None;
    }
    if buf.len() as u64 > MAX_LINE && buf.last() != Some(&b'\n') {
        return Some(Err(()));
    }
    Some(String::from_utf8(buf).map(|s| s.trim_end().to_string()).map_err(|_| ()))
}

fn handle(stream: TcpStream, tx: &Sender<Request>, token: &str, ctx: &egui::Context) {
    let Ok(mut out) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    while let Some(line) = read_line(&mut reader) {
        let Ok(line) = line else {
            let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": format!("Request too large or not UTF-8 (max {MAX_LINE} bytes)")}}));
            return;
        };
        if line.is_empty() {
            continue;
        }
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
            let link = p["source"].as_str() == Some(crate::mcp::SOURCE_LINK);
            let (rtx, rrx) = channel();
            tx.send(Request { cmd, link, reply: rtx }).map_err(|_| (-32000, "Glyph is closing".to_string()))?;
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
    use crate::mcp::send_at;

    #[test]
    fn bridge_rejects_wrong_token_and_runs_valid_requests() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || accept(listener, tx, "s3cret".into(), egui::Context::default()));
        // a fake UI thread answering requests
        std::thread::spawn(move || {
            while let Ok(r) = rx.recv() {
                let _ = r.reply.send(if r.cmd.code == "state.summary" { Ok(json!({"ok": r.cmd.code, "link": r.link})) } else { Err("nope".into()) });
            }
        });
        let bad = send_at(addr, "guess", &Cmd::new("state.summary"), false).unwrap();
        assert!(bad.unwrap_err().contains("token"));
        let good = send_at(addr, "s3cret", &Cmd::new("state.summary"), false).unwrap().unwrap();
        assert_eq!((&good["ok"], &good["link"]), (&json!("state.summary"), &json!(false)));
        let link = send_at(addr, "s3cret", &Cmd::new("state.summary"), true).unwrap().unwrap();
        assert_eq!(link["link"], true, "links are marked so the app always asks before changes");
        let alias = send_at(addr, "s3cret", &Cmd::new("icon.reset"), false).unwrap();
        assert_eq!(alias.unwrap_err(), "nope", "action errors come back as JSON-RPC errors");
    }

    #[test]
    fn tokens_are_32_random_bytes_in_hex() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b, "fresh randomness each time");
        // not all one byte value (a stuck RNG)
        assert!(a.as_bytes().windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn oversized_requests_and_extra_clients_are_refused() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, _rx) = channel::<Request>();
        std::thread::spawn(move || accept(listener, tx, "t".into(), egui::Context::default()));
        // a line past the cap gets an error and the connection closes
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let big = vec![b'x'; MAX_LINE as usize + 10];
        let _ = s.write_all(&big);
        let mut reply = String::new();
        let _ = BufReader::new(&s).read_line(&mut reply);
        assert!(reply.contains("too large"), "got {reply:?}");
        // MAX_CLIENTS idle connections held open: the next one is told it's busy
        let held: Vec<TcpStream> = (0..MAX_CLIENTS).map(|_| TcpStream::connect(addr).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(200));
        let extra = TcpStream::connect(addr).unwrap();
        extra.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut busy = String::new();
        let _ = BufReader::new(&extra).read_line(&mut busy);
        assert!(busy.contains("busy"), "got {busy:?}");
        drop(held);
    }
}
