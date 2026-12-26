# koko-mcp

Ultra-token-efficient **Model Context Protocol (MCP)** stdio server that lets **Antigravity** or **Claude Desktop** inspect your screen, push crisp visual cards onto Koko's overlay, and (when explicitly unlocked) control Windows mouse, keyboard, clipboard, and apps.

## Why It Burns Almost Zero Quota

- **Compact tool schemas:** All 8 tools total `< 4,500` chars (`~900` tokens in `tools/list`).
- **Metadata-first screen reads:** `koko_screen_context` defaults to `include_image: false` (active window title + rect only, ~25 tokens).
- **`dHash` frame skipping:** Pass `last_dhash` when requesting screenshots — if the screen hasn't changed (`Hamming <= 3`), Koko returns `{ unchanged: true }` and saves `~1,032` vision tokens per skipped call.
- **Truncated outputs:** Window titles, clipboard reads, and error messages are capped strictly.
- **Safety lock on by default:** `koko_input_action`, clipboard writes, and `koko_open` return HTTP `403` until you toggle **Allow MCP Mouse/Keyboard Control** in Koko Settings.

## Build & Test

```bash
cd koko/mcp
npm install
npm run build
npm test
```

## Connect to Antigravity / Claude Desktop

Add this to your `mcp_config.json` (or Claude Desktop's `%APPDATA%\Claude\claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "koko": {
      "command": "node",
      "args": ["C:/path/to/koko/mcp/dist/index.js"]
    }
  }
}
```

> Koko automatically creates and reads its local bearer token from `%LOCALAPPDATA%\koko\bridge.token` (or `~/.local/share/koko/bridge.token` on Linux). The bridge binds strictly to `127.0.0.1:47821`.

## Optional Environment Variables

- `KOKO_BRIDGE_URL` — defaults to `http://127.0.0.1:47821`
- `KOKO_BRIDGE_TOKEN` — override the token directly
- `KOKO_BRIDGE_TOKEN_FILE` — custom path to `bridge.token`

## Exposed Tools (8)

| Tool | Purpose | Safety Lock |
|---|---|---|
| `koko_screen_context` | Active window metadata + optional `dHash`-deduped JPEG | Always on |
| `koko_list_windows` | Compact `{h, t, r}` list of visible windows | Always on |
| `koko_show_visual` | Push `takeaway`, `diagram`, `table`, `formula`, or `code_diff` cards to Koko | Always on |
| `koko_overlay_control` | `clear`, `status`, `mood`, or `request_lasso` | Always on |
| `koko_focus_window` | Focus a window by `hwnd` or title query | Always on |
| `koko_input_action` | Click, double-click, type text, hotkey, or scroll | **Locked (403)** until enabled |
| `koko_clipboard` | Read (truncated) or write Windows clipboard | Write **locked (403)** |
| `koko_open` | Open an app, file, or URL safely (no shell metachars) | **Locked (403)** until enabled |
