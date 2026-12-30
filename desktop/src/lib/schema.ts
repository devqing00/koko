// Strict types, safe recursive-descent math evaluator (zero eval()!),
// collision-avoiding card layout solver, and token runway estimator.

export type EyeMood =
  | 'idle'
  | 'listening'
  | 'scanning'
  | 'thinking'
  | 'happy'
  | 'alert'
  | 'silent'
  | 'mcp';

export interface HitRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface TakeawayCard {
  kind: 'takeaway';
  title: string;
  body: string;
  accent?: string | null;
  anchor_x?: number;
  anchor_y?: number;
}

export interface DiagramNode {
  id: string;
  label: string;
  value?: number | null;
  detail: string;
  highlight?: boolean;
  // Optional normalized [0..1] pin coordinates for `annotated` variant
  x?: number;
  y?: number;
}

export interface DiagramCard {
  kind: 'diagram';
  variant: 'flow' | 'graph' | 'timeline' | 'bars' | 'annotated';
  title: string;
  nodes: DiagramNode[];
  cropImage?: string;
  anchor_x?: number;
  anchor_y?: number;
}

export interface TableCard {
  kind: 'table';
  title: string;
  columns: string[];
  rows: (string | number)[][];
  highlight_row?: number | null;
  anchor_x?: number;
  anchor_y?: number;
}

export interface FormulaVar {
  name: string;
  label: string;
  min: number;
  max: number;
  step: number;
  default: number;
  unit?: string;
}

export interface FormulaCard {
  kind: 'formula';
  title: string;
  expression: string;
  display: string;
  unit?: string;
  vars: FormulaVar[];
  note?: string;
  anchor_x?: number;
  anchor_y?: number;
}

export interface CodeDiffCard {
  kind: 'code_diff';
  title: string;
  lang?: string;
  before: string;
  after: string;
  note?: string;
  anchor_x?: number;
  anchor_y?: number;
}

export type VisualCard =
  | TakeawayCard
  | DiagramCard
  | TableCard
  | FormulaCard
  | CodeDiffCard;

export interface VisualDeck {
  id: string;
  topic: string;
  say: string;
  checked_by_code?: boolean;
  source?: 'gemini' | 'mcp' | 'demo';
  anchorRect?: HitRect;
  cards: VisualCard[];
}

export interface AppSettings {
  ai_backend: 'auto' | 'antigravity' | 'gemini';
  agy_model: string;
  model_tier: 'saver' | 'balanced' | 'deep';
  default_mode: 'silent' | 'voice';
  voice_name: string;
  daily_budget_usd: number;
  allow_mcp_control: boolean;
  allow_mcp_input: boolean;
  allow_agent_actions: boolean;
  shortcut: string;
  credit_pool_usd: number;
  user_name: string;
  onboarding_complete: boolean;
  wake_word_enabled: boolean;
  wake_allow_solo: boolean;
  start_with_windows: boolean;
  mic_device: string;
  wake_sensitivity: 'sensitive' | 'balanced' | 'strict';
}

export interface KokoVoiceOption {
  id: 'Kore' | 'Puck' | 'Leda' | 'Charon' | 'Aoede' | 'Zephyr';
  tone: string;
  desc: string;
}

export const KOKO_VOICES: KokoVoiceOption[] = [
  { id: 'Kore', tone: 'Firm · Clear', desc: 'Crisp, focused explainer for docs & code' },
  { id: 'Puck', tone: 'Upbeat · Quick', desc: 'Snappy, energetic everyday companion' },
  { id: 'Leda', tone: 'Light · Warm', desc: 'Gentle, calm tone for late-night reading' },
  { id: 'Charon', tone: 'Deep · Steady', desc: 'Composed, grounded analytical voice' },
  { id: 'Aoede', tone: 'Breezy · Natural', desc: 'Conversational, fluid back-and-forth' },
  { id: 'Zephyr', tone: 'Bright · Crisp', desc: 'Airy, clear delivery with tight pacing' },
];

export const DEFAULT_SETTINGS: AppSettings = {
  ai_backend: 'gemini',
  agy_model: '',
  model_tier: 'saver',
  default_mode: 'voice',
  voice_name: 'Kore',
  daily_budget_usd: 15.0,
  allow_mcp_control: true,
  allow_mcp_input: false,
  allow_agent_actions: true,
  shortcut: 'Ctrl+Alt+K',
  credit_pool_usd: 80,
  user_name: '',
  onboarding_complete: false,
  wake_word_enabled: true,
  wake_allow_solo: true,
  start_with_windows: true,
  mic_device: '',
  wake_sensitivity: 'balanced',
};

function asDisplayString(val: unknown): string {
  if (typeof val === 'string') return val.trim();
  if (typeof val === 'number' || typeof val === 'boolean') return String(val);
  if (Array.isArray(val)) {
    return val
      .map((item) => asDisplayString(item))
      .filter(Boolean)
      .map((line) => (line.startsWith('• ') ? line : `• ${line}`))
      .join('\n');
  }
  return '';
}

/**
 * Coerces loose or partially-formatted card payloads from Gemini Live / MCP into a guaranteed
 * renderable VisualCard so CardWindow can NEVER display a blank card.
 */
export function normalizeVisualCard(raw: unknown, fallbackTitle = 'Visual Note'): VisualCard {
  if (typeof raw === 'string') {
    return { kind: 'takeaway', title: fallbackTitle, body: raw.trim() || fallbackTitle };
  }
  if (!raw || typeof raw !== 'object') {
    return { kind: 'takeaway', title: fallbackTitle, body: fallbackTitle };
  }
  const obj = raw as Record<string, unknown>;
  const title = asDisplayString(obj.title ?? obj.heading ?? obj.name) || fallbackTitle;
  const rawKind = asDisplayString(obj.kind ?? obj.type).toLowerCase();

  const anchorRawX = Number(obj.anchor_x);
  const anchorRawY = Number(obj.anchor_y);
  const anchorPatch: { anchor_x?: number; anchor_y?: number } = {};
  if (obj.anchor_x != null && Number.isFinite(anchorRawX)) {
    anchorPatch.anchor_x = Math.min(1000, Math.max(0, anchorRawX));
  }
  if (obj.anchor_y != null && Number.isFinite(anchorRawY)) {
    anchorPatch.anchor_y = Math.min(1000, Math.max(0, anchorRawY));
  }

  const resolvedKind = (() => {
    if (['takeaway', 'summary', 'note', 'card', 'key_takeaway'].includes(rawKind)) return 'takeaway';
    if (['diagram', 'flow', 'graph', 'timeline', 'bars', 'chart'].includes(rawKind)) return 'diagram';
    if (['table', 'comparison'].includes(rawKind)) return 'table';
    if (['formula', 'math', 'calc'].includes(rawKind)) return 'formula';
    if (['code_diff', 'diff', 'code'].includes(rawKind)) return 'code_diff';
    if (obj.before != null || obj.after != null) return 'code_diff';
    if (Array.isArray(obj.columns) || Array.isArray(obj.rows)) return 'table';
    if (typeof obj.expression === 'string' && Array.isArray(obj.vars)) return 'formula';
    if (Array.isArray(obj.nodes)) return 'diagram';
    return 'takeaway';
  })();

  const toTakeaway = (): TakeawayCard => {
    const body =
      asDisplayString(
        obj.body ?? obj.content ?? obj.text ?? obj.summary ?? obj.description ?? obj.points ?? obj.bullets
      ) || title;
    const accent = asDisplayString(obj.accent ?? obj.badge ?? obj.callout) || null;
    return { kind: 'takeaway', title, body, accent, ...anchorPatch };
  };

  if (resolvedKind === 'diagram' && Array.isArray(obj.nodes)) {
    const rawVariant = asDisplayString(obj.variant || rawKind).toLowerCase();
    const variant: DiagramCard['variant'] =
      rawVariant === 'timeline'
        ? 'timeline'
        : rawVariant === 'bars' || rawVariant === 'chart'
          ? 'bars'
          : rawVariant === 'annotated'
            ? 'annotated'
            : rawVariant === 'graph'
              ? 'graph'
              : 'flow';
    const nodes: DiagramNode[] = obj.nodes
      .map((n, idx): DiagramNode | null => {
        if (!n || typeof n !== 'object') return null;
        const no = n as Record<string, unknown>;
        const label = asDisplayString(no.label ?? no.title ?? no.name);
        if (!label) return null;
        return {
          id: asDisplayString(no.id) || String(idx + 1),
          label,
          value: typeof no.value === 'number' ? no.value : null,
          detail: asDisplayString(no.detail ?? no.description ?? no.text),
          highlight: Boolean(no.highlight),
        };
      })
      .filter((n): n is DiagramNode => n !== null);
    if (nodes.length > 0) return { kind: 'diagram', variant, title, nodes, ...anchorPatch };
    return toTakeaway();
  }

  if (resolvedKind === 'table' && Array.isArray(obj.columns) && Array.isArray(obj.rows)) {
    const columns = obj.columns.map(asDisplayString).filter(Boolean);
    const rows = obj.rows
      .filter(Array.isArray)
      .map((r) => (r as unknown[]).map((c) => (typeof c === 'number' ? c : asDisplayString(c))))
      .filter((r) => r.length > 0);
    if (columns.length > 0 && rows.length > 0) {
      return {
        kind: 'table',
        title,
        columns,
        rows,
        highlight_row: typeof obj.highlight_row === 'number' ? obj.highlight_row : null,
        ...anchorPatch,
      };
    }
    return toTakeaway();
  }

  if (resolvedKind === 'formula' && typeof obj.expression === 'string' && Array.isArray(obj.vars)) {
    const expression = obj.expression.trim();
    const vars: FormulaVar[] = obj.vars
      .map((v): FormulaVar | null => {
        if (!v || typeof v !== 'object') return null;
        const vo = v as Record<string, unknown>;
        const name = asDisplayString(vo.name);
        if (!name) return null;
        const min = Number(vo.min ?? 0);
        const max = Math.max(min + 0.0001, Number(vo.max ?? 100));
        const step = Number(vo.step ?? 1) > 0 ? Number(vo.step) : 1;
        const defRaw = Number(vo.default ?? (min + max) / 2);
        return {
          name,
          label: asDisplayString(vo.label) || name,
          min,
          max,
          step,
          default: Math.min(max, Math.max(min, Number.isFinite(defRaw) ? defRaw : min)),
          unit: asDisplayString(vo.unit) || undefined,
        };
      })
      .filter((v): v is FormulaVar => v !== null);
    if (expression && vars.length > 0) {
      return {
        kind: 'formula',
        title,
        expression,
        display: asDisplayString(obj.display) || expression,
        unit: asDisplayString(obj.unit) || undefined,
        vars,
        note: asDisplayString(obj.note) || undefined,
        ...anchorPatch,
      };
    }
    return toTakeaway();
  }

  if (resolvedKind === 'code_diff') {
    const before = asDisplayString(obj.before);
    const after = asDisplayString(obj.after ?? obj.code);
    if (before || after) {
      return {
        kind: 'code_diff',
        title,
        lang: asDisplayString(obj.lang) || 'text',
        before,
        after,
        note: asDisplayString(obj.note) || undefined,
        ...anchorPatch,
      };
    }
  }

  return toTakeaway();
}

export interface TokenLedger {
  today_date: string;
  today_input_tokens: number;
  today_output_tokens: number;
  today_usd: number;
  lifetime_input_tokens: number;
  lifetime_output_tokens: number;
  lifetime_usd: number;
  calls_today: number;
  cache_hits: number;
  skipped_unchanged_screens: number;
}

// ============================================================
// Safe Recursive-Descent Math Evaluator (Zero eval() / new Function!)
// Supports: + - * / ^ ( ), numbers, variables, pi, e, sqrt, exp, sin, cos, tan, log, ln, abs, min, max
// ============================================================
type Tok =
  | { t: 'num'; v: number }
  | { t: 'id'; v: string }
  | { t: 'op'; v: string }
  | { t: 'lp' }
  | { t: 'rp' }
  | { t: 'comma' };

function tokenizeMath(expr: string): Tok[] {
  const tokens: Tok[] = [];
  let i = 0;
  while (i < expr.length) {
    const ch = expr[i];
    if (/\s/.test(ch)) {
      i++;
      continue;
    }
    if (/[0-9.]/.test(ch)) {
      let s = '';
      while (i < expr.length && /[0-9.]/.test(expr[i])) s += expr[i++];
      const v = Number(s);
      if (!Number.isFinite(v)) throw new Error(`Bad number: ${s}`);
      tokens.push({ t: 'num', v });
      continue;
    }
    if (/[a-zA-Z_]/.test(ch)) {
      let s = '';
      while (i < expr.length && /[a-zA-Z0-9_]/.test(expr[i])) s += expr[i++];
      tokens.push({ t: 'id', v: s });
      continue;
    }
    if ('+-*/^'.includes(ch)) {
      tokens.push({ t: 'op', v: ch });
      i++;
      continue;
    }
    if (ch === '(') {
      tokens.push({ t: 'lp' });
      i++;
      continue;
    }
    if (ch === ')') {
      tokens.push({ t: 'rp' });
      i++;
      continue;
    }
    if (ch === ',') {
      tokens.push({ t: 'comma' });
      i++;
      continue;
    }
    throw new Error(`Unsupported character: ${ch}`);
  }
  return tokens;
}

const MATH_FUNCS: Record<string, (...args: number[]) => number> = {
  sqrt: (x) => Math.sqrt(Math.max(0, x)),
  exp: (x) => Math.exp(x),
  sin: (x) => Math.sin(x),
  cos: (x) => Math.cos(x),
  tan: (x) => Math.tan(x),
  log: (x) => (x > 0 ? Math.log10(x) : NaN),
  ln: (x) => (x > 0 ? Math.log(x) : NaN),
  abs: (x) => Math.abs(x),
  min: (...xs) => Math.min(...xs),
  max: (...xs) => Math.max(...xs),
};

export function evalMathExpr(expr: string, vars: Record<string, number>): number {
  const toks = tokenizeMath(expr);
  let pos = 0;

  const peek = () => toks[pos];
  const consume = () => toks[pos++];

  function parseExpr(): number {
    let left = parseTerm();
    while (peek()?.t === 'op' && ((peek() as { v: string }).v === '+' || (peek() as { v: string }).v === '-')) {
      const op = (consume() as { v: string }).v;
      const right = parseTerm();
      left = op === '+' ? left + right : left - right;
    }
    return left;
  }

  function parseTerm(): number {
    let left = parsePower();
    while (peek()?.t === 'op' && ((peek() as { v: string }).v === '*' || (peek() as { v: string }).v === '/')) {
      const op = (consume() as { v: string }).v;
      const right = parsePower();
      left = op === '*' ? left * right : left / right;
    }
    return left;
  }

  function parsePower(): number {
    const base = parseUnary();
    if (peek()?.t === 'op' && (peek() as { v: string }).v === '^') {
      consume();
      const exp = parsePower();
      return Math.pow(base, exp);
    }
    return base;
  }

  function parseUnary(): number {
    if (peek()?.t === 'op' && (peek() as { v: string }).v === '-') {
      consume();
      return -parseUnary();
    }
    if (peek()?.t === 'op' && (peek() as { v: string }).v === '+') {
      consume();
      return parseUnary();
    }
    return parsePrimary();
  }

  function parsePrimary(): number {
    const tok = peek();
    if (!tok) throw new Error('Unexpected end of expression');
    if (tok.t === 'num') {
      consume();
      return tok.v;
    }
    if (tok.t === 'lp') {
      consume();
      const v = parseExpr();
      if (peek()?.t === 'rp') consume();
      return v;
    }
    if (tok.t === 'id') {
      consume();
      if (peek()?.t === 'lp') {
        consume();
        const args: number[] = [];
        if (peek()?.t !== 'rp') {
          args.push(parseExpr());
          while (peek()?.t === 'comma') {
            consume();
            args.push(parseExpr());
          }
        }
        if (peek()?.t === 'rp') consume();
        const fnKey = tok.v.toLowerCase();
        const fn = Object.prototype.hasOwnProperty.call(MATH_FUNCS, fnKey) ? MATH_FUNCS[fnKey] : undefined;
        if (!fn) throw new Error(`Unknown function: ${tok.v}`);
        return fn(...args);
      }
      if (tok.v === 'pi' || tok.v === 'PI') return Math.PI;
      if (tok.v === 'e' || tok.v === 'E') return Math.E;
      if (Object.prototype.hasOwnProperty.call(vars, tok.v)) return vars[tok.v];
      throw new Error(`Unknown variable: ${tok.v}`);
    }
    throw new Error('Invalid syntax in math expression');
  }

  const out = parseExpr();
  if (pos < toks.length) throw new Error('Unexpected trailing tokens in math expression');
  return Number.isFinite(out) ? out : 0;
}

// ============================================================
// Greedy Collision-Avoiding Placement Solver
// Places cards cleanly beside the user's lassoed region without covering it or the capsule!
// ============================================================
function overlapArea(a: HitRect, b: HitRect): number {
  const ox = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
  const oy = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
  return ox > 0 && oy > 0 ? ox * oy : 0;
}

function rectDistance(a: HitRect, b: HitRect): number {
  const dx = Math.max(0, b.x - (a.x + a.w), a.x - (b.x + b.w));
  const dy = Math.max(0, b.y - (a.y + a.h), a.y - (b.y + b.h));
  return Math.hypot(dx, dy);
}

export function placeVisualCards(
  sizes: { w: number; h: number }[],
  viewport: { w: number; h: number },
  capsuleRect: HitRect,
  anchor?: HitRect
): { x: number; y: number }[] {
  const pad = 20;
  const gap = 24;
  const placed: HitRect[] = [];
  const anchorPadded = anchor
    ? { x: anchor.x - 10, y: anchor.y - 10, w: anchor.w + 20, h: anchor.h + 20 }
    : undefined;

  for (let idx = 0; idx < sizes.length; idx++) {
    const s = sizes[idx];
    const maxX = Math.max(pad, viewport.w - pad - s.w);
    const maxY = Math.max(pad + 44, viewport.h - pad - s.h);
    const defaultX = sizes.length === 1 ? maxX : pad + ((maxX - pad) * idx) / Math.max(1, sizes.length - 1);

    const xs = [maxX, pad, defaultX, (pad + maxX) / 2];
    const ys = [pad + 54, capsuleRect.y - gap - s.h, maxY * 0.45];

    const refs = anchorPadded ? [anchorPadded, ...placed] : placed;
    for (const ref of refs) {
      xs.push(ref.x + ref.w + gap, ref.x - gap - s.w, ref.x);
      ys.push(ref.y, ref.y + ref.h + gap, ref.y - gap - s.h);
    }

    let best: HitRect = { x: maxX, y: pad + 54, w: s.w, h: s.h };
    let bestScore = Infinity;

    for (const cx of xs) {
      for (const cy of ys) {
        const cand: HitRect = {
          x: Math.min(maxX, Math.max(pad, cx)),
          y: Math.min(maxY, Math.max(pad + 44, cy)),
          w: s.w,
          h: s.h,
        };
        let score = 140 * overlapArea(cand, capsuleRect);
        for (const p of placed) {
          score += 120 * overlapArea(cand, p);
          if (Math.abs(p.x - cand.x) < s.w * 0.6 && Math.abs(p.y - cand.y) < s.h * 0.6) {
            score += 4000;
          }
        }
        if (anchorPadded) {
          score += 36 * overlapArea(cand, anchorPadded) + rectDistance(cand, anchorPadded) * 0.45;
          if (viewport.w >= 1000 && cand.x < anchorPadded.x + anchorPadded.w - 4) {
            score += 1200;
          }
        } else {
          // Prefer right column so left-side documents stay open
          score += (maxX - cand.x) * 0.35 + Math.abs(cand.y - (pad + 54)) * 0.2;
        }
        if (score < bestScore) {
          bestScore = score;
          best = cand;
        }
      }
    }
    placed.push(best);
  }

  return placed.map(({ x, y }) => ({ x, y }));
}

// ============================================================
// Token Efficiency & $80 Credit Runway Estimator
// ============================================================
export const TIER_ESTIMATES = {
  saver: { label: 'Ultra-Saver · 3.5 Lite', avgIn: 650, avgOut: 260, inRate: 0.30, outRate: 2.50 },
  balanced: { label: 'Balanced · 3.8 Flash', avgIn: 650, avgOut: 320, inRate: 0.75, outRate: 3.75 },
  deep: { label: 'Deep · 4 Neon', avgIn: 650, avgOut: 420, inRate: 3.00, outRate: 15.00 },
} as const;

export function estimateQueriesForCredit(creditUsd: number, tier: keyof typeof TIER_ESTIMATES): number {
  const t = TIER_ESTIMATES[tier];
  const perCall = (t.avgIn * t.inRate + t.avgOut * t.outRate) / 1_000_000;
  return perCall > 0 ? Math.floor(creditUsd / perCall) : 0;
}
