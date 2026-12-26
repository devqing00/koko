import { z } from 'zod';

export function truncateText(s: string, maxChars: number): string {
  if (s.length <= maxChars) return s;
  return `${s.slice(0, Math.max(0, maxChars - 1))}…`;
}

export function compactWindows(
  windows: Array<{ hwnd: number; title: string; rect: { x: number; y: number; w: number; h: number } }>,
  max = 12
) {
  return windows.slice(0, max).map((w) => ({
    h: w.hwnd,
    t: truncateText(w.title, 72),
    r: [Math.round(w.rect.x), Math.round(w.rect.y), Math.round(w.rect.w), Math.round(w.rect.h)],
  }));
}

export const SessionSavings = {
  skippedFrames: 0,
  estTokensSaved: 0,
  recordSkip(tokens = 1032) {
    this.skippedFrames += 1;
    this.estTokensSaved += tokens;
  },
};

export const VisualCardSchema = z.discriminatedUnion('kind', [
  z.object({
    kind: z.literal('takeaway'),
    title: z.string().max(80),
    body: z.string().max(320),
    accent: z.string().max(80).nullable().optional(),
    chips: z.array(z.string().max(64)).max(4).optional(),
  }),
  z.object({
    kind: z.literal('diagram'),
    title: z.string().max(80),
    variant: z.enum(['flow', 'timeline', 'bars', 'annotated']),
    nodes: z
      .array(
        z.object({
          id: z.string().max(24).optional(),
          label: z.string().max(48),
          detail: z.string().max(140).default(''),
          value: z.number().nullable().optional(),
          highlight: z.boolean().optional(),
          x: z.number().min(0).max(1).optional(),
          y: z.number().min(0).max(1).optional(),
        })
      )
      .min(1)
      .max(6),
  }),
  z.object({
    kind: z.literal('table'),
    title: z.string().max(80),
    columns: z.array(z.string().max(32)).min(1).max(4),
    rows: z.array(z.array(z.union([z.string().max(64), z.number()])).max(4)).min(1).max(8),
    highlight_row: z.number().int().min(0).nullable().optional(),
  }),
  z.object({
    kind: z.literal('formula'),
    title: z.string().max(80),
    expression: z.string().max(160),
    display: z.string().max(120),
    unit: z.string().max(16).optional(),
    vars: z
      .array(
        z.object({
          name: z.string().max(12),
          label: z.string().max(32),
          min: z.number(),
          max: z.number(),
          step: z.number().positive(),
          default: z.number(),
          unit: z.string().max(16).optional(),
        })
      )
      .min(1)
      .max(4),
    note: z.string().max(160).optional(),
  }),
  z.object({
    kind: z.literal('code_diff'),
    title: z.string().max(80),
    lang: z.string().max(24).optional(),
    before: z.string().max(600),
    after: z.string().max(600),
    note: z.string().max(180).optional(),
  }),
]);

export const VisualDeckInputSchema = z.object({
  topic: z.string().max(80),
  say: z.string().max(160).optional(),
  cards: z.array(VisualCardSchema).min(1).max(4),
  checked_by_code: z.boolean().optional(),
});

export function okJson(obj: unknown) {
  return {
    content: [{ type: 'text' as const, text: JSON.stringify(obj) }],
  };
}

export function errText(err: unknown) {
  const msg = err instanceof Error ? err.message : String(err);
  return {
    isError: true,
    content: [{ type: 'text' as const, text: JSON.stringify({ ok: false, error: truncateText(msg, 280) }) }],
  };
}
