# Glyph Roadmap

Windows first, then macOS, then Android. Each step reuses the same Rust core: the icon editor,
the offline shaders, the AI engines and the Action Codes / MCP layer.

## v0.1 — Windows Studio (current)

- **Install:** per-user `setup.exe` (no admin) and a portable `.zip`, each with a `.sha256`.
- **Finder + QuickLook browser:** Windows icons, apps, file types, Live Folders and profiles in a
  three-pane workspace with real 256 / 64 / 32 / 16 px previews.
- **Figma-style Icon Editor:** artboards on a pan/zoom canvas, batch restyling, background and card
  removal, multi-size `.ico` export, drag-and-drop and "Edit with Glyph" from Explorer.
- **Styles:** five offline shaders (Glassmorphism, Gradient & Mesh, Skeuomorphism, Neumorphism,
  Line / Glyph) plus bring-your-own-key AI engines: OpenAI Image Edit, Fal.ai Flux and Local
  ComfyUI, with keys in Windows Credential Manager.
- **For AI assistants:** Action Codes, `glyph://` links and `glyph-mcp.exe` for Claude Desktop and
  Cursor.

## v0.2 — macOS

- `.icns` export with every Retina size.
- Native icon assignment for files, folders and apps through `NSWorkspace`, with restore.
- API keys in the macOS Keychain.
- Universal (Apple silicon + Intel) signed `.dmg` builds.

## v0.3 — Android icon packs

- Export an icon pack `.apk` straight from the desktop canvas, compatible with popular launchers
  (`appfilter.xml`, `drawable.xml`, icon masks).
- Material You adaptive icons: separate foreground / background layers and themed monochrome icons.

---

Ideas and requests are welcome in [Issues](https://github.com/Snoopiam/glyph/issues).
