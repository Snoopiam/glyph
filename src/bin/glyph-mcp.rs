//! glyph-mcp: a small stdio MCP server for Claude Desktop, Cursor and other MCP clients.
//! It has no window; it forwards tool calls to the running Glyph app over the local bridge
//! (starting glyph.exe from the same folder if needed).
// shared with glyph.exe; this program only needs the MCP + registry half of them
#[allow(dead_code)]
#[path = "../mcp.rs"]
mod mcp;
#[allow(dead_code)]
#[path = "../registry.rs"]
mod registry;

fn main() {
    std::process::exit(mcp::mcp_main());
}
