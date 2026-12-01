---
name: glyph-studio
description: Drive Glyph — Icon Studio & Customizer for Windows through its typed Action Codes, glyph:// links or the glyph-mcp MCP server. Use when asked to find, restyle, batch-edit, export, apply or restore Windows icons (file types, system icons, apps, folders), set Live Folders, or switch icon profiles with Glyph.
---

# Glyph Studio

Glyph changes Windows icons (file types, This PC / Recycle Bin / special folders, app shortcuts,
folders) and has an Icon Editor with a multi-artboard canvas. Every action is an **Action Code**,
and the same code works in four places:

| Where | Form |
|---|---|
| MCP (Claude Desktop, Cursor) | tool `editor_stylize` with `{"style": "glass", "scope": "selected"}` — tool name = code with `.` → `_` |
| Ctrl+K bar in Glyph | `editor.stylize style=glass scope=selected` |
| Link | `glyph://editor.stylize?style=glass&scope=selected` |
| Script | `glyph.exe --run "editor.stylize style=glass scope=selected"` (prints JSON) |

Text form: `code key=value key="value with spaces"`. Links URL-encode values; `glyph://nav/open?view=apps`
(slashes) equals `glyph://nav.open?view=apps`. `actions.list` returns every code with its JSON schema.

## Setup (MCP)

```json
{ "mcpServers": { "glyph": { "command": "C:\\Program Files\\Glyph\\glyph-mcp.exe", "args": [] } } }
```

Claude Desktop: Settings → Developer → Edit Config. Cursor: `.cursor/mcp.json`. `glyph-mcp.exe` starts
`glyph.exe` from its own folder if Glyph isn't running. Glyph → Settings → Preferences has a copy button
with the right path.

## Safety rules (always)

1. **Look before you change.** Start with `state.summary` or `targets.list` to get exact target ids.
2. **Preview first.** Every code that changes Windows (`icon.apply`, `icon.restore`, `icon.reset_all`,
   `editor.apply`, `editor.export`, `folder.live_set`, `profile.apply`, `shortcuts.repair`) accepts
   `preview_only=true`. Call it that way first and show the user what `would` change.
3. **The user confirms.** Real changes pop an Allow / Deny prompt inside Glyph unless the user turned on
   "Let assistants apply changes without asking". A `"The user declined"` error means stop, don't retry.
4. Every change keeps a backup; `icon.restore id=…` puts the exact original back. Drive icons and the
   "every folder" icon need administrator rights (`needs_admin: true` in `targets.list`).
5. Never invent ids or file paths. Paths must be absolute.

## Batch restyle workflow

```text
targets.list kind=windows query=folder            -> ids, e.g. dir:downloads, dir:documents
editor.load id="dir:downloads|dir:documents"       -> two artboards, both selected
editor.adjust scope=selected squircle=true shadow=0.4
editor.stylize style=glass scope=selected strength=0.8 prompt=ocean
editor.preview artboard=0 size=256                 -> PNG image: show it to the user
editor.list                                        -> index, name, target, selected, styled
editor.apply id=dir:downloads artboard=0 preview_only=true   -> check, then without preview_only
editor.export format=ico scope=selected path=C:\Users\me\Desktop\icons   (folder for batch)
```

`scope` = `focused` (default) | `selected` | `all`. `editor.select artboards=0,2 focus=0` changes the
selection; `editor.load` makes the newly loaded artboards the selection. Up to 12 artboards.

## Action Codes

| Code | Arguments (★ required) | Changes Windows |
|---|---|---|
| `nav.open` | ★view: overview, editor, settings, windows, apps, files, live, profiles · item (target id → selected in QuickLook) · tab | |
| `state.summary` | — | |
| `targets.list` | kind: files, windows, apps, all · query · custom (bool) · limit (1–500) | |
| `icons.custom` · `styles.list` · `profiles.list` · `actions.list` | — | |
| `icon.apply` | ★id · ★icon (.ico/.png/.jpg path, or .exe/.dll`,index`) | yes |
| `icon.restore` | ★id | yes |
| `icon.reset_all` | — | yes |
| `editor.load` | id (several with `\|`) · path (PNG/SVG/ICO/JPG, several with `\|`) | |
| `editor.list` | — | |
| `editor.select` | ★artboards: all, none or `0,2` · focus | |
| `editor.adjust` | scale 0.5–1 · radius 0–1 · squircle · remove_bg · shadow 0–1 · tint 0–1 · accent `#0a84ff` · scope | |
| `editor.stylize` | ★style: glass, mesh, skeuo, neu, line · strength 0–1 · prompt · scope | |
| `editor.preview` | size 16–512 · artboard | |
| `editor.export` | ★format: ico, png · ★path (file; folder when scope is selected/all) · scope | yes |
| `editor.apply` | ★id · artboard | yes |
| `folder.live_set` | enabled (bool) · preset 0–9 | yes |
| `profile.apply` | ★name | yes |
| `profile.save` | ★name | |
| `settings.theme` | ★value: light, dark, system | |
| `cache.refresh` | — | |
| `shortcuts.repair` | — | yes |

Plus `nav.overview`, `nav.windows`, `nav.apps`, `nav.files`, `nav.editor`, `nav.live`, `nav.profiles`,
`nav.settings tab=…`. Old names still work: `editor.open`→`editor.load`, `editor.style`→`editor.stylize`,
`icon.reset`→`icon.restore`, `live.on`/`live.off`/`live.color`→`folder.live_set`.

## Target ids

`ft:.pdf` (file type) · `sys:thispc`, `sys:bin_empty`, `sys:network` (Windows icons) ·
`dir:downloads` (special folders) · `drive:C` · `app:<full .lnk path>` (shortcuts). Copy them from
`targets.list`; numbers and booleans may be sent as JSON values or strings (`75%` = 0.75).
