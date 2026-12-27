# koko — Zero-Lag Windows AI Desktop Companion & MCP Server

**koko** is a native Windows transparent desktop overlay (`Tauri v2` + `Rust` + `React/Canvas`) that watches your screen, draws live spatial annotations directly over open apps, responds with crisp interactive visual cards, speaks over **Gemini Live 1** or your **Antigravity CLI quota** (`agy`), and exposes a lean 9-tool **MCP server** for Antigravity and Claude.

- **Landing Page Repository:** https://github.com/devqing00/koko-landing
- **Windows installer:** [`koko-setup.exe`](./koko-setup.exe), a real per-user installer (Start Menu, optional desktop icon and autostart, uninstaller, WebView2 check). Run it, then finish the 5-step setup. koko then waits silently in the tray until you say "Hey koko" or press Ctrl+Alt+K.

## Highlights (v3)

- **Zero-Lag Overlay Architecture**: Ref-driven global Windows cursor eye-tracking (0 React re-renders on cursor movement), direct GPU `transform` springs during drag/glide/peek, smart idle Canvas pause, event-driven click-through hit regions, and zero-blur solid editorial surfaces.
- **Persistent Warm Antigravity Daemon (`stream-json`)**: Keeps `agy --input-format stream-json --output-format stream-json` warm in the background so you can run Koko on your Antigravity quota with multi-turn memory and zero Gemini API key required.
- **1-Click MCP Setup**: Settings → **Connect koko-mcp to Antigravity (1-Click)** safely merges `"koko"` into `%USERPROFILE%\.gemini\config\mcp_config.json`.
- **Live Screen Drawing / Spatial Annotations**: Draw click-through vermilion arrows, optical circles, highlight boxes, and numbered callout pins directly on top of PDFs, editors, and browsers via Gemini Live 1 or MCP (`koko_annotate`).
- **Instant Text-Selection Quick-Action (`Ctrl+Shift+E`)**: Highlight any text in any app and get instant Explain / Summarize / Check Math / Simplify cards using **0 screenshot tokens**.
- **Magnetic Edge-Docking & Proximity Peek**: Drag the 50×50 floating Orb to the left or right screen edge to tuck it halfway into the bezel; approach with your cursor to spring it out.
- **Strict Token Efficiency**: Perceptual `dHash` frame skipping, local LRU visual cache (0-token repeats), smart model tier escalation (`gemini-3.5-flash-lite` → `gemini-3.8-flash` → `gemini-4-neon`), and daily USD spend caps.

## Global Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+K` | Circle any screen region to inspect & visualize |
| `Ctrl+Shift+E` | Quick-action on highlighted text (0 screenshot tokens) |
| `Ctrl+Shift+L` | Toggle Live Voice (Gemini Live 1 or Free Voice → Antigravity) |
| `Esc` | Dismiss visual cards / annotations / cancel active action |
| `Ctrl+Shift+Q` | Instant quit (cleanly shuts down warm `agy` daemon) |

## Repository Structure

```text
├── desktop/                # Tauri v2 + Rust backend & React/Vite overlay UI
│   ├── src/                # Zero-lag KokoEyes, VisualStage, ScreenAnnotations, QuickSelectionBar
│   └── src-tauri/          # Win32 cursor/input/capture, Gemini Live 1, warm agy daemon, HTTP bridge
├── mcp/                    # Lean 9-tool TypeScript stdio MCP server for Antigravity / Claude
└── koko-setup.exe          # Windows installer
```

## Development & Tests

```bash
# 1. Frontend tests & build
cd desktop && npm install && npm test && npm run build

# 2. Rust unit tests (17 tests)
cd desktop/src-tauri && cargo test --no-default-features --lib

# 3. MCP server tests & build
cd mcp && npm install && npm run build && npm test
```

On Windows, run `desktop/build-windows.ps1` (or `cargo build --release --features custom-protocol`) to compile a self-contained `koko.exe`.
