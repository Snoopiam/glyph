"""Live end-to-end check: drives glyph-mcp.exe over stdio against a real running Glyph.

Usage:  python scripts/mcp_e2e.py [target/release]
Starts glyph.exe (minimized) if it isn't running, then speaks MCP to glyph-mcp.exe exactly the way
Claude Desktop does. Nothing on the PC changes: every Windows-changing call uses preview_only.
"""
import base64, json, os, socket, subprocess, sys, tempfile, time

BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "target", "release"))
APP, MCP = os.path.join(BIN, "glyph.exe"), os.path.join(BIN, "glyph-mcp.exe")
fails = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (f"  ({detail})" if detail else ""))
    if not ok:
        fails.append(name)


def bridge_up():
    try:
        socket.create_connection(("127.0.0.1", 47811), 0.5).close()
        return True
    except OSError:
        return False


started = None
if not bridge_up():
    started = subprocess.Popen([APP, "--minimized"])
    for _ in range(60):
        if bridge_up():
            break
        time.sleep(0.5)
check("glyph.exe bridge listening on 127.0.0.1:47811", bridge_up())

boards_before = None
mcp = subprocess.Popen([MCP], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
seq = 0


def rpc(method, params=None):
    global seq
    seq += 1
    mcp.stdin.write(json.dumps({"jsonrpc": "2.0", "id": seq, "method": method, "params": params or {}}) + "\n")
    mcp.stdin.flush()
    line = mcp.stdout.readline()
    if not line:  # EOF: the server exited instead of answering
        raise RuntimeError(f"glyph-mcp closed stdout during {method} (exit code {mcp.poll()})")
    return json.loads(line)


def result(resp):
    if "error" in resp:
        raise RuntimeError(f"JSON-RPC error: {resp['error']}")
    return resp["result"]


def tool(name, **args):
    resp = rpc("tools/call", {"name": name, "arguments": args})
    if "error" in resp:  # protocol-level failure: report it like a tool error so the run goes on
        return {"isError": True, "content": []}, None, str(resp["error"])
    r = resp["result"]
    text = next((c["text"] for c in r.get("content", []) if c.get("type") == "text"), "")
    data = None
    try:
        data = json.loads(text)
    except ValueError:
        pass
    return r, data, text


try:
    init = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}})
    check("initialize", result(init)["serverInfo"]["name"] == "glyph")
    mcp.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    tools = {t["name"]: t for t in result(rpc("tools/list"))["tools"]}
    want = ["nav_open", "state_summary", "targets_list", "editor_load", "editor_list", "editor_select", "editor_stylize", "editor_preview", "editor_export", "editor_apply", "icon_apply", "icon_restore", "folder_live_set", "profile_apply"]
    check("tools/list has every Phase 3 tool", all(w in tools for w in want), f"{len(tools)} tools")
    scope = tools.get("editor_stylize", {}).get("inputSchema", {}).get("properties", {}).get("scope", {})
    check("typed schema (scope enum)", scope.get("enum") == ["focused", "selected", "all"])

    _, summary, _ = tool("state_summary")
    check("state_summary", summary is not None and "targets" in summary, json.dumps(summary.get("targets")) if summary else "")
    custom_before = tool("icons_custom")[1]

    _, apps, _ = tool("targets_list", kind="windows", limit=5)
    ids = [a["id"] for a in (apps or {}).get("targets", [])]
    check("targets_list", len(ids) >= 2, ", ".join(ids[:3]))
    if len(ids) < 2:
        raise RuntimeError("need two Windows targets for the rest of the run")

    # the editor as it was, so finally: can close what this run adds and restore the selection
    boards_before = tool("editor_list")[1] or []

    _, nav, _ = tool("nav_open", view="windows", item=ids[0])
    check("nav_open with item (QuickLook selection)", nav and nav.get("selected") == ids[0])

    r, loaded, text = tool("editor_load", id="|".join(ids[:2]))
    check("editor_load (2 targets as artboards)", not r.get("isError") and loaded and len(loaded["loaded"]) == 2, text[:120] if r.get("isError") else "")
    _, boards, _ = tool("editor_list")
    sel = [b["index"] for b in boards or [] if b["selected"]]
    check("freshly loaded artboards are the selection", len(sel) >= 2, f"selected {sel}")
    if not sel:
        raise RuntimeError("no artboard selected after editor_load")

    r, st, text = tool("editor_stylize", style="glass", scope="selected", strength=0.8)
    check("editor_stylize scope=selected (batch)", not r.get("isError") and st and len(st["styled"]) == len(sel), text[:160])
    _, boards, _ = tool("editor_list")
    check("selected artboards are styled", bool(boards) and all(b["styled"] for b in boards if b["selected"]))

    r, _, _ = tool("editor_preview", size=128, artboard=sel[0])
    img = next((c for c in r.get("content", []) if c.get("type") == "image"), None)
    png = base64.b64decode(img["data"]) if img else b""
    check("editor_preview returns a 128px PNG image", png[:8] == b"\x89PNG\r\n\x1a\n" and int.from_bytes(png[16:20], "big") == 128)

    outdir = os.path.join(tempfile.gettempdir(), "glyph-e2e-export")
    r, ex, text = tool("editor_export", format="ico", scope="selected", path=outdir, preview_only=True)
    check("editor_export preview_only lists one file per selected artboard", ex and ex.get("dry_run") and len(ex.get("would", {}).get("write", [])) == len(sel), text[:160])
    check("preview_only wrote nothing", not os.path.exists(outdir))

    r, ap, text = tool("editor_apply", id=ids[0], preview_only=True)
    check("editor_apply preview_only", ap and ap.get("dry_run"), text[:160])
    r, rs, text = tool("icon_restore", id=ids[0], preview_only=True)
    check("icon_restore preview_only", rs and rs.get("dry_run"), text[:160])
    r, lv, text = tool("folder_live_set", enabled=True, preset=2, preview_only=True)
    check("folder_live_set preview_only", lv and lv.get("dry_run"), text[:160])
    check("nothing on the PC changed", tool("icons_custom")[1] == custom_before)

    r, _, text = tool("editor_stylize", style="nope")
    check("bad arguments come back as a tool error", r.get("isError") is True, text)

    try:
        run = subprocess.run([APP, "--run", "editor.list"], capture_output=True, text=True, timeout=30)
        check("glyph.exe --run (scripts) uses the same bridge", run.returncode == 0 and "index" in run.stdout, run.stderr.strip())
    except subprocess.TimeoutExpired:  # subprocess.run already killed it
        check("glyph.exe --run (scripts) uses the same bridge", False, "timed out after 30 s")
except Exception as e:
    check("run finished without an exception", False, repr(e))
finally:
    # close the artboards this run added (appended after the ones already there), then put the
    # old selection back
    if boards_before is not None and mcp.poll() is None:
        try:
            now = tool("editor_list")[1] or []
            extra = [b["index"] for b in now if b["index"] >= len(boards_before)]
            if extra:
                tool("editor_close", artboards=",".join(map(str, extra)))
            old_sel = [str(b["index"]) for b in boards_before if b.get("selected")]
            tool("editor_select", artboards=",".join(old_sel) if old_sel else "none")
        except Exception as e:
            print(f"warning: couldn't restore the editor: {e!r}")
    try:
        mcp.stdin.close()
    except OSError:
        pass
    try:
        mcp.wait(5)
    except subprocess.TimeoutExpired:
        mcp.kill()
        mcp.wait()
    if started:
        started.terminate()
        try:
            started.wait(5)
        except subprocess.TimeoutExpired:
            started.kill()

print(f"\n{'ALL PASSED' if not fails else str(len(fails)) + ' FAILED: ' + ', '.join(fails)}")
sys.exit(1 if fails else 0)
