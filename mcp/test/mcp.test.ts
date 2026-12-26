import assert from 'node:assert/strict';
import http from 'node:http';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const MCP_ENTRY = path.resolve(__dirname, '../src/index.js');

interface MockState {
  lastVisual: Record<string, unknown> | null;
  lastOverlay: Record<string, unknown> | null;
  lastScreenReq: Record<string, unknown> | null;
  allowInput: boolean;
}

function startMockBridge(token: string, state: MockState): Promise<{ port: number; close: () => Promise<void> }> {
  const server = http.createServer((req, res) => {
    if (req.headers.authorization !== `Bearer ${token}`) {
      res.writeHead(401, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'Unauthorized' }));
      return;
    }
    let body = '';
    req.on('data', (chunk) => (body += chunk));
    req.on('end', () => {
      const json = body ? (JSON.parse(body) as Record<string, unknown>) : {};
      res.setHeader('Content-Type', 'application/json');

      if (req.method === 'GET' && req.url === '/windows') {
        res.end(
          JSON.stringify({
            windows: [
              { hwnd: 42, title: 'Service_Renewal_2026.pdf', rect: { x: 40, y: 50, w: 900, h: 650 } },
              { hwnd: 77, title: 'server.ts - VS Code', rect: { x: 100, y: 80, w: 1000, h: 700 } },
            ],
          })
        );
        return;
      }

      if (req.method === 'POST' && req.url === '/screen') {
        state.lastScreenReq = json;
        if (!json.include_image) {
          res.end(JSON.stringify({ active_window: { hwnd: 42, title: 'Service_Renewal_2026.pdf' }, image_included: false }));
          return;
        }
        if (json.last_dhash === 'a4f8c01234567890') {
          res.end(JSON.stringify({ active_window: { hwnd: 42, title: 'Service_Renewal_2026.pdf' }, dhash: 'a4f8c01234567890', unchanged: true, tokens_saved_est: 1032 }));
          return;
        }
        res.end(JSON.stringify({ active_window: { hwnd: 42, title: 'Service_Renewal_2026.pdf' }, dhash: 'a4f8c01234567890', width: 896, height: 504, approx_vision_tokens: 760, image_base64: 'AA==' }));
        return;
      }

      if (req.method === 'POST' && req.url === '/visual') {
        state.lastVisual = json;
        const cards = Array.isArray(json.cards) ? json.cards.length : 0;
        res.end(JSON.stringify({ ok: true, cards }));
        return;
      }

      if (req.method === 'POST' && req.url === '/overlay') {
        state.lastOverlay = json;
        res.end(JSON.stringify({ ok: true, action: json.action }));
        return;
      }

      if (req.method === 'POST' && req.url === '/focus') {
        res.end(JSON.stringify({ ok: true, window: { hwnd: 77, title: 'server.ts - VS Code' } }));
        return;
      }

      if (req.method === 'POST' && req.url === '/input') {
        if (!state.allowInput) {
          res.writeHead(403);
          res.end(JSON.stringify({ error: 'OS input locked' }));
          return;
        }
        res.end(JSON.stringify({ ok: true, detail: 'clicked' }));
        return;
      }

      if (req.method === 'POST' && req.url === '/clipboard') {
        if (json.mode === 'write' && !state.allowInput) {
          res.writeHead(403);
          res.end(JSON.stringify({ error: 'Clipboard write locked' }));
          return;
        }
        res.end(JSON.stringify({ ok: true, text: 'hello '.repeat(400) }));
        return;
      }

      if (req.method === 'POST' && req.url === '/open') {
        if (!state.allowInput) {
          res.writeHead(403);
          res.end(JSON.stringify({ error: 'Open locked' }));
          return;
        }
        res.end(JSON.stringify({ ok: true, opened: json.target }));
        return;
      }

      if (req.method === 'POST' && req.url === '/annotate') {
        const count = Array.isArray(json.items) ? json.items.length : 0;
        res.end(JSON.stringify({ ok: true, count }));
        return;
      }

      res.writeHead(404);
      res.end(JSON.stringify({ error: 'not found' }));
    });
  });

  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      const port = typeof addr === 'object' && addr ? addr.port : 0;
      resolve({
        port,
        close: () => new Promise<void>((r) => server.close(() => r())),
      });
    });
  });
}

test('koko-mcp exposes 9 ultra-lean tools and enforces token efficiency + safety lock', async () => {
  const token = 'test-bearer-token-0123456789abcdef';
  const state: MockState = { lastVisual: null, lastOverlay: null, lastScreenReq: null, allowInput: false };
  const bridge = await startMockBridge(token, state);

  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [MCP_ENTRY],
    env: {
      ...process.env,
      KOKO_BRIDGE_URL: `http://127.0.0.1:${bridge.port}`,
      KOKO_BRIDGE_TOKEN: token,
    },
  });

  const client = new Client({ name: 'koko-test-client', version: '1.0.0' });
  try {
    await client.connect(transport);

    // 1. Check tool count & strict schema token budget
    const { tools } = await client.listTools();
    assert.equal(tools.length, 9);
    const schemaChars = JSON.stringify(tools).length;
    assert.ok(schemaChars < 4800, `Expected lean tools/list < 4800 chars, got ${schemaChars}`);

    // 2. koko_screen_context defaults to metadata-only (0 vision tokens!)
    const scr0 = await client.callTool({ name: 'koko_screen_context', arguments: {} });
    assert.equal(state.lastScreenReq?.include_image, false);
    const scr0Text = (scr0.content as Array<{ text: string }>)[0].text;
    assert.match(scr0Text, /"image":false/);

    // 3. koko_screen_context skips unchanged screen via dHash
    const scrSkip = await client.callTool({
      name: 'koko_screen_context',
      arguments: { include_image: true, last_dhash: 'a4f8c01234567890' },
    });
    const scrSkipJson = JSON.parse((scrSkip.content as Array<{ text: string }>)[0].text);
    assert.equal(scrSkipJson.unchanged, true);
    assert.equal(scrSkipJson.saved_est, 1032);

    // 4. koko_list_windows returns compact items
    const wins = await client.callTool({ name: 'koko_list_windows', arguments: { limit: 5 } });
    const winsJson = JSON.parse((wins.content as Array<{ text: string }>)[0].text);
    assert.equal(winsJson.windows.length, 2);
    assert.equal(winsJson.windows[0].h, 42);

    // 5. koko_show_visual forwards rich cards cleanly (takeaway + diagram + formula + code_diff)
    const vis = await client.callTool({
      name: 'koko_show_visual',
      arguments: {
        topic: 'Savings Math',
        say: 'Adjusted to $10,985',
        checked_by_code: true,
        cards: [
          {
            kind: 'takeaway',
            title: 'Key Point',
            body: 'Auto-renews at $29/mo unless canceled 30 days prior.',
            accent: 'Save $204/yr',
          },
          {
            kind: 'diagram',
            variant: 'flow',
            title: 'Steps',
            nodes: [
              { label: 'Read', detail: 'Check clause 4.2' },
              { label: 'Cancel', detail: '30 days prior', highlight: true },
            ],
          },
          {
            kind: 'formula',
            title: 'Compound growth',
            expression: 'm * 12 * ((1 + r / 100)^y - 1) / (r / 100)',
            display: 'FV = 12m·((1+r)^y-1)/r',
            unit: '$',
            vars: [{ name: 'm', label: 'Monthly', min: 50, max: 500, step: 25, default: 150, unit: '$' }],
            note: 'Zero tokens on drag.',
          },
          {
            kind: 'code_diff',
            title: 'Parallel upload',
            lang: 'ts',
            before: 'await uploadOne(f);',
            after: 'await Promise.all(items.map(uploadOne));',
            note: 'Runs concurrently.',
          },
        ],
      },
    });
    const visJson = JSON.parse((vis.content as Array<{ text: string }>)[0].text);
    assert.equal(visJson.ok, true);
    assert.equal(visJson.cards, 4);
    assert.equal(state.lastVisual?.topic, 'Savings Math');
    const forwardedCards = state.lastVisual?.cards as Array<{ kind: string; nodes?: Array<{ id: string }> }>;
    assert.equal(forwardedCards[1].nodes?.[0].id, '1');
    assert.equal(forwardedCards[1].nodes?.[1].id, '2');

    // 6. koko_overlay_control + koko_focus_window
    const ov = await client.callTool({ name: 'koko_overlay_control', arguments: { action: 'mood', mood: 'mcp' } });
    assert.equal(JSON.parse((ov.content as Array<{ text: string }>)[0].text).ok, true);
    assert.equal(state.lastOverlay?.mood, 'mcp');

    const foc = await client.callTool({ name: 'koko_focus_window', arguments: { query: 'server.ts' } });
    assert.equal(JSON.parse((foc.content as Array<{ text: string }>)[0].text).ok, true);

    // 7. koko_input_action respects default 403 safety lock
    const inp = await client.callTool({ name: 'koko_input_action', arguments: { action: 'click', x: 100, y: 200 } });
    assert.equal(inp.isError, true);
    assert.match((inp.content as Array<{ text: string }>)[0].text, /403/);

    // 8. koko_clipboard read truncates & koko_open locked
    const cb = await client.callTool({ name: 'koko_clipboard', arguments: { mode: 'read', max_chars: 120 } });
    const cbJson = JSON.parse((cb.content as Array<{ text: string }>)[0].text);
    assert.ok(cbJson.text.length <= 120);

    const op = await client.callTool({ name: 'koko_open', arguments: { target: 'https://example.com' } });
    assert.equal(op.isError, true);
    assert.match((op.content as Array<{ text: string }>)[0].text, /403/);
  } finally {
    await client.close();
    await bridge.close();
  }
});
