<p align="center"><img src="assets/glyph-logo.svg" width="128" alt="Glyph logo: a faceted sapphire G"></p>

<h1 align="center">Glyph — Icon Studio & Customizer for Windows</h1>

<p align="center">Restyle every icon on your PC: file types, This PC and Recycle Bin, special folders, apps, whole folder trees.<br>
Free and open source (MIT). Native Rust, no account, nothing leaves your PC.<br>
<a href="../../releases/latest">Download</a> · <a href="ROADMAP.md">Roadmap</a></p>

<p align="center"><img src="docs/screenshots/overview.png" width="860" alt="Glyph's Overview: the sapphire G app icon, restore point, stats, jump-in cards and health"></p>

## Highlights

- **Finder + QuickLook workspace.** Browse Windows, Apps, File Types, Live Folders and Profiles in a
  three-pane layout: grouped sidebar, a list / column / grid browser with keyboard navigation, and a
  persistent QuickLook inspector with a large preview over a generated wallpaper, the real
  256 / 64 / 32 / 16 px bitmaps, and preview-only quick styles before you press **Apply Icon**.
- **Figma-style Icon Editor.** Drop PNG, SVG or ICO files or pick system icons from the Assets tree; each
  becomes a 256 px artboard on a pan/zoom dot-grid canvas with live 64 / 16 px previews. Select several
  and restyle them together: Glassmorphism, Gradient & Mesh, Skeuomorphism, Neumorphism, Line / Glyph,
  plus padding, squircle mask, background removal, drop shadow and accent tint. Export one `.ico` per
  artboard in one go.
<p align="center"><img src="docs/screenshots/apps.png" width="860" alt="Glyph browsing Apps with the QuickLook inspector open on Google Chrome"></p>

- **Optional AI engines.** Besides the offline shader, render styles with OpenAI Image Edit, Fal.ai
  Flux or your own Local ComfyUI. Keys stay in Windows Credential Manager ([details](#ai-engines-optional)).
- **Live Folders.** Design one folder icon on a Windows 11, Windows 10 or macOS folder base and paint
  every folder in the places you choose.
- **Edit with Glyph.** Optional Explorer right-click entry (per user, no admin) and drag-and-drop from
  Explorer open any picture, file or folder straight in the Icon Editor.
- **Profiles, Icon Guard, Troubleshoot.** Save whole looks, notice when Windows undoes your icons,
  refresh the icon cache, repair shortcuts.
- **Safe by design.** Changes are per-user (HKCU, your folders, your shortcuts) and every change keeps a
  backup, so **Restore** puts back the exact original. Data lives in `%APPDATA%\Glyph`.
- **Built for AI assistants.** Every view and action has an Action Code, a `glyph://` link and an MCP
  tool, so Claude Desktop or Cursor can browse, batch-restyle, preview and (with your OK) apply.

<p align="center"><img src="docs/screenshots/editor.png" width="860" alt="The Icon Editor canvas with three artboards, two restyled together"></p>

## AI engines (optional)

<p align="center"><img src="docs/screenshots/ai-engines.png" width="860" alt="Settings, AI Engines: masked OpenAI and Fal.ai key fields saved to Windows Credential Manager, and the local ComfyUI address and workflow picker"></p>

The five styles render offline with the built-in shader, no setup. For true 3D renders pick an
engine in the Icon Editor: **OpenAI Image Edit** (`gpt-image-1` by default, another GPT Image model can be set in Settings), **Fal.ai Flux** (image-to-image)
or **Local ComfyUI**. Add keys in Settings → AI Engines; they are stored as Windows credentials
(`Glyph/openai`, `Glyph/fal`), never in Glyph's files. ComfyUI uses a built-in img2img graph with
your first checkpoint, or your own API-format workflow with `{{image}}`, `{{prompt}}`,
`{{denoise}}` and `{{seed}}` placeholders. Each engine gets the style's prompt plus your Prompt
modifier and Style strength. Action Codes always use the offline shader.

## Install

Windows 10 or 11, x64. From [Releases](../../releases):

- **Installer (recommended):** `Glyph-v<version>-win64-setup.exe`. Installs for your user only into
  `%LOCALAPPDATA%\Programs\Glyph`, no admin prompt. Adds a Start menu shortcut (desktop optional),
  registers `glyph://` links, and by default puts Glyph on your `PATH` so `glyph-mcp.exe` can be
  used by name in Claude Desktop / Cursor configs. Uninstall from Settings → Apps; it also removes
  the `glyph://` handler and any "Edit with Glyph" menu entries (your icons and backups in
  `%APPDATA%\Glyph` stay, so Restore keeps working).
- **Portable:** `Glyph-v<version>-win64-portable.zip`. Unzip anywhere and run `glyph.exe`.

Each file has a `.sha256` next to it to check the download.

## Connect Claude Desktop or Cursor (MCP)

`glyph-mcp.exe` is a small console program (no window) that speaks MCP over stdio and forwards tool calls
to the running Glyph app over a local, token-protected bridge (127.0.0.1 only). It starts `glyph.exe`
from its own folder if Glyph isn't open.

**Claude Desktop:** Settings → Developer → Edit Config, add, restart Claude:

```json
{
  "mcpServers": {
    "glyph": { "command": "C:\\Tools\\Glyph\\glyph-mcp.exe", "args": [] }
  }
}
```

**Cursor:** the same block in `.cursor/mcp.json` (or Settings → MCP → Add). With the installer's PATH
option on, `"command": "glyph-mcp.exe"` is enough.

Glyph → Settings → Preferences → *Connect Claude or Cursor* copies this with the right path filled in.
Turn on **Developer / AI Action Codes** there to see each button's code and `glyph://` link on hover
(right-click copies the code, Shift+right-click the link).

Anything that changes Windows asks for your **Allow** inside Glyph first, and every such tool takes
`preview_only=true` to show exactly what would change. An agent skill with the full workflow lives in
[`.github/skills/glyph-studio/SKILL.md`](.github/skills/glyph-studio/SKILL.md).

## Action Codes

One code, four ways to run it: the **Ctrl+K** bar, a **link**, a **script**, or an **MCP tool**
(name = code with `.` → `_`).

```text
editor.stylize style=glass scope=selected            Ctrl+K
glyph://editor.stylize?style=glass&scope=selected    link (registered for your user on first launch)
glyph.exe --run "editor.stylize style=glass"         script, prints JSON
editor_stylize {"style":"glass","scope":"selected"}  MCP
```

| Code | Arguments (★ required) | Changes Windows |
|---|---|:-:|
| `nav.open` | ★`view` overview/editor/settings/windows/apps/files/live/profiles · `item` target id · `tab` | |
| `state.summary` | — | |
| `targets.list` | `kind` files/windows/apps/all · `query` · `custom` · `limit` | |
| `icons.custom`, `styles.list`, `profiles.list`, `actions.list` | — | |
| `icon.apply` | ★`id` · ★`icon` (.ico/.png/.jpg, or .exe/.dll`,index`) | ✓ |
| `icon.restore` | ★`id` | ✓ |
| `icon.reset_all` | — | ✓ |
| `editor.load` | `id` and/or `path` (several separated by `\|`) | |
| `editor.list` | — | |
| `editor.select` | ★`artboards` all/none/`0,2` · `focus` | |
| `editor.adjust` | `scale` `radius` `squircle` `remove_bg` `shadow` `tint` `accent` · `scope` | |
| `editor.stylize` | ★`style` glass/mesh/skeuo/neu/line · `strength` · `prompt` · `scope` | |
| `editor.preview` | `size` 16–512 · `artboard` | |
| `editor.export` | ★`format` ico/png · ★`path` (folder when `scope` is selected/all) · `scope` | ✓ |
| `editor.apply` | ★`id` · `artboard` | ✓ |
| `folder.live_set` | `enabled` · `preset` 0–9 · `base` win11/win10/macos | ✓ |
| `profile.apply` | ★`name` | ✓ |
| `profile.save` | ★`name` | |
| `settings.theme` | ★`value` light/dark/system | |
| `cache.refresh` | — | |
| `shortcuts.repair` | — | ✓ |

`scope` is `focused` (default), `selected` or `all`. Shortcuts `nav.windows`, `nav.apps`, `nav.files`,
`nav.editor`, `nav.live`, `nav.profiles`, `nav.settings` also exist, and older names keep working
(`editor.open`, `editor.style`, `icon.reset`, `live.on` / `live.off` / `live.color`).
`actions.list` returns all of it with JSON schemas.

## Build from source

```powershell
cargo build --release          # target\release\glyph.exe and glyph-mcp.exe
cargo test
python scripts\mcp_e2e.py target\release   # live MCP check against a running Glyph (changes nothing)
```

Needs Rust (MSVC, or GNU with MinGW `dlltool` on PATH).

Developer flags: `--screenshot out.png` renders ~120 frames, saves a picture and exits;
`--page overview|windows|apps|files[:0|1|2]|live|profiles|editor|settings[:tab]` opens a page directly
(the number picks list / column / grid); `--light` forces light mode; `--style glass|mesh|skeuo|neu|line` picks the editor style; `--engine openai|fal|comfy` picks the editor engine; `--scroll-end` scrolls Settings
to the bottom; `--minimized` starts minimized.

## Releases

Pushing a tag like `v0.1.2` runs [`.github/workflows/release.yml`](.github/workflows/release.yml): it
tests and builds both programs for Windows x64, packs `Glyph-v0.1.2-win64-portable.zip`, compiles the
Inno Setup installer [`installer/glyph.iss`](installer/glyph.iss) into `Glyph-v0.1.2-win64-setup.exe`,
writes `.sha256` checksums and publishes a GitHub release. Running the workflow by hand builds the
same files as artifacts without publishing. Locally: `glyph.exe --export-icon dist\glyph.ico`, then
`iscc /DAppVersion=0.1.2 installer\glyph.iss`.

## Author

Created by **[Snoopiam](https://github.com/Snoopiam)**. Source, releases and issues live at
[github.com/Snoopiam/glyph](https://github.com/Snoopiam/glyph); where Glyph goes next (macOS, then
Android icon packs) is in the [roadmap](ROADMAP.md).

## License

MIT, see [LICENSE](LICENSE).
