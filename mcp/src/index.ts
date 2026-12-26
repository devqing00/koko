#!/usr/bin/env node
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { z } from 'zod';
import { KokoClient } from './client.js';
import { compactWindows, errText, okJson, SessionSavings, truncateText, VisualDeckInputSchema } from './compact.js';

const client = new KokoClient();
const server = new McpServer({ name: 'koko', version: '1.0.0' });

// 1. Screen context — metadata-only by default; JPEG only when explicitly requested
server.tool(
  'koko_screen_context',
  'Active window + optional screen image (metadata-only default; pass last_dhash to skip unchanged frames).',
  {
    include_image: z.boolean().optional(),
    last_dhash: z.string().optional(),
    crop: z.object({ x: z.number(), y: z.number(), w: z.number(), h: z.number() }).optional(),
    max_width: z.number().int().min(320).max(1600).optional(),
  },
  async ({ include_image = false, last_dhash, crop, max_width }) => {
    try {
      const data = await client.request<Record<string, unknown>>('POST', '/screen', {
        include_image,
        last_dhash,
        crop,
        max_width,
      });

      if (data.unchanged === true) {
        const saved = typeof data.tokens_saved_est === 'number' ? data.tokens_saved_est : 1032;
        SessionSavings.recordSkip(saved);
        return okJson({
          unchanged: true,
          dhash: data.dhash,
          active: data.active_window,
          saved_est: saved,
        });
      }

      if (include_image && typeof data.image_base64 === 'string') {
        const meta = {
          active: data.active_window,
          dhash: data.dhash,
          w: data.width,
          h: data.height,
          tok_est: data.approx_vision_tokens,
        };
        return {
          content: [
            { type: 'text' as const, text: JSON.stringify(meta) },
            { type: 'image' as const, data: data.image_base64, mimeType: 'image/jpeg' },
          ],
        };
      }

      return okJson({ active: data.active_window, image: false });
    } catch (err) {
      return errText(err);
    }
  }
);

// 2. List open windows (compact tuple format saves tokens)
server.tool(
  'koko_list_windows',
  'List visible windows as compact {h,t,r:[x,y,w,h]} items.',
  { limit: z.number().int().min(1).max(20).optional() },
  async ({ limit = 12 }) => {
    try {
      const data = await client.request<{
        windows: Array<{ hwnd: number; title: string; rect: { x: number; y: number; w: number; h: number } }>;
      }>('GET', '/windows');
      return okJson({ windows: compactWindows(data.windows ?? [], limit) });
    } catch (err) {
      return errText(err);
    }
  }
);

// 3. Push rich interactive visual cards onto Koko's transparent overlay
server.tool(
  'koko_show_visual',
  'Draw 1-4 cards: takeaway{title,body,accent?}|diagram{title,variant:flow|timeline|bars|annotated,nodes[{id?,label,detail,value?,highlight?}]}|table{title,columns,rows,highlight_row?}|formula{title,expression,display,unit?,vars[{name,label,min,max,step,default,unit?}],note?}|code_diff{title,lang?,before,after,note?}.',
  {
    topic: z.string().max(80),
    say: z.string().max(160).optional(),
    cards: z.array(z.record(z.unknown())).min(1).max(4),
    checked_by_code: z.boolean().optional(),
  },
  async ({ topic, say, cards, checked_by_code }) => {
    const parsed = VisualDeckInputSchema.safeParse({ topic, say, cards, checked_by_code });
    if (!parsed.success) {
      return errText(new Error(`Invalid visual deck: ${parsed.error.issues[0]?.message ?? 'schema mismatch'}`));
    }
    const normalizedCards = parsed.data.cards.map((card) =>
      card.kind === 'diagram'
        ? {
            ...card,
            nodes: card.nodes.map((n, i) => ({ ...n, id: n.id ?? String(i + 1) })),
          }
        : card
    );
    try {
      const res = await client.request('POST', '/visual', {
        topic: parsed.data.topic,
        say: parsed.data.say ?? parsed.data.topic,
        cards: normalizedCards,
        checked_by_code: parsed.data.checked_by_code ?? false,
      });
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 4. Overlay & eye mood control
server.tool(
  'koko_overlay_control',
  'Control overlay: clear, status, mood, or request_lasso.',
  {
    action: z.enum(['clear', 'status', 'mood', 'request_lasso']),
    text: z.string().max(160).optional(),
    mood: z.enum(['idle', 'listening', 'thinking', 'scanning', 'happy', 'silent', 'mcp', 'alert']).optional(),
  },
  async ({ action, text, mood }) => {
    try {
      const res = await client.request('POST', '/overlay', { action, text, mood });
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 5. Focus window by hwnd or title substring
server.tool(
  'koko_focus_window',
  'Focus a window by hwnd (h) or title query.',
  {
    hwnd: z.number().int().optional(),
    query: z.string().max(80).optional(),
  },
  async ({ hwnd, query }) => {
    try {
      const res = await client.request('POST', '/focus', { hwnd, query });
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 6. OS input actions (locked 403 unless user opts in inside Koko Settings)
server.tool(
  'koko_input_action',
  'Mouse/key action (click, double_click, type_text, hotkey, scroll). Requires Input Unlock.',
  {
    action: z.enum(['click', 'double_click', 'type_text', 'hotkey', 'scroll']),
    x: z.number().int().optional(),
    y: z.number().int().optional(),
    dx: z.number().int().optional(),
    dy: z.number().int().optional(),
    text: z.string().max(1000).optional(),
    keys: z.array(z.string().max(16)).max(4).optional(),
  },
  async (params) => {
    try {
      const payload =
        params.action === 'click' || params.action === 'double_click'
          ? { action: params.action, x: params.x ?? 0, y: params.y ?? 0 }
          : params.action === 'type_text'
            ? { action: params.action, text: params.text ?? '' }
            : params.action === 'hotkey'
              ? { action: params.action, keys: params.keys ?? [] }
              : { action: params.action, dx: params.dx ?? 0, dy: params.dy ?? -120 };
      const res = await client.request('POST', '/input', payload);
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 7. Clipboard read (default max 1200 chars) or write (locked unless Input Unlock)
server.tool(
  'koko_clipboard',
  'Read (truncated) or write Windows clipboard.',
  {
    mode: z.enum(['read', 'write']),
    text: z.string().max(4000).optional(),
    max_chars: z.number().int().min(64).max(8000).optional(),
  },
  async ({ mode, text, max_chars = 1200 }) => {
    try {
      const res = await client.request<{ ok: boolean; text?: string; bytes?: number }>('POST', '/clipboard', {
        mode,
        text,
        max_chars,
      });
      if (mode === 'read' && typeof res.text === 'string') {
        return okJson({ ok: true, text: truncateText(res.text, max_chars) });
      }
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 8. Open URL/file/app safely (locked unless Input Unlock; shell metacharacters blocked)
server.tool(
  'koko_open',
  'Open an app, file path, or URL safely. Requires Input Unlock.',
  { target: z.string().min(1).max(400) },
  async ({ target }) => {
    try {
      const res = await client.request('POST', '/open', { target });
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

// 9. Draw live spatial annotations (arrows, circles, boxes, numbered pins) directly over screen
server.tool(
  'koko_annotate',
  'Draw arrows/circles/boxes/pins directly on screen (0..1000 coords). item:{kind:arrow|circle|box|pin,x,y,x2?,y2?,w?,h?,label?,num?}.',
  {
    items: z.array(z.record(z.unknown())).max(8),
    ttl_sec: z.number().int().min(2).max(60).optional(),
  },
  async ({ items, ttl_sec = 14 }) => {
    try {
      const res = await client.request('POST', '/annotate', { items, ttl_sec });
      return okJson(res);
    } catch (err) {
      return errText(err);
    }
  }
);

async function main() {
  const transport = new StdioServerTransport();
  await server.connect(transport);
}

main().catch((err) => {
  process.stderr.write(`koko-mcp fatal: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
