import { useEffect, useRef, useState } from 'react';
import { KeyTakeawayCard } from '../components/primitives/KeyTakeawayCard';
import { DiagramCardView } from '../components/primitives/DiagramCard';
import { SmartTableCard } from '../components/primitives/SmartTableCard';
import { InteractiveFormulaCard } from '../components/primitives/InteractiveFormulaCard';
import { CodeDiffCardView } from '../components/primitives/CodeDiffCard';
import { ipcInvoke, ipcListen, isTauri, startNativeDrag } from '../lib/ipc';
import { normalizeVisualCard, type VisualCard } from '../lib/schema';

export interface CardSlotPayload {
  deck_id: string;
  slot: number;
  total: number;
  card: unknown;
  checked_by_code?: boolean;
  source?: string;
}

function parseSlotFromHash(): number {
  if (typeof window === 'undefined') return 0;
  const qIndex = window.location.hash.indexOf('?');
  if (qIndex === -1) return 0;
  const params = new URLSearchParams(window.location.hash.slice(qIndex + 1));
  const n = Number(params.get('slot') ?? '0');
  return Number.isFinite(n) ? Math.max(0, Math.min(2, n)) : 0;
}

function serializeCardToText(card: VisualCard): string {
  switch (card.kind) {
    case 'takeaway':
      return `## ${card.title}\n${card.body}${card.accent ? `\n\n> ${card.accent}` : ''}`;
    case 'diagram':
      return `## ${card.title}\n${card.nodes
        .map((n, i) => `${i + 1}. **${n.label}**${n.value != null ? ` (${n.value})` : ''}${n.detail ? ` — ${n.detail}` : ''}`)
        .join('\n')}`;
    case 'table': {
      const head = `| ${card.columns.join(' | ')} |`;
      const sep = `| ${card.columns.map(() => '---').join(' | ')} |`;
      const rows = card.rows.map((r) => `| ${r.join(' | ')} |`).join('\n');
      return `## ${card.title}\n${head}\n${sep}\n${rows}`;
    }
    case 'formula':
      return `## ${card.title}\n${card.display}${card.note ? `\n${card.note}` : ''}`;
    case 'code_diff':
      return `## ${card.title}\n\`\`\`${card.lang || 'text'}\n${card.after}\n\`\`\`${card.note ? `\n${card.note}` : ''}`;
    default:
      return '';
  }
}

export function CardWindow() {
  const slot = parseSlotFromHash();
  const [data, setData] = useState<CardSlotPayload | null>(null);
  const [copied, setCopied] = useState(false);
  const rootRef = useRef<HTMLElement | null>(null);
  const resizeTimerRef = useRef<number | null>(null);

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;

    void ipcInvoke<CardSlotPayload | null>('get_card_slot', { slot })
      .then((res) => {
        if (alive && res) setData(res);
      })
      .catch(() => {});

    let unlisten: (() => void) | null = null;
    void ipcListen<CardSlotPayload>('koko://card-data', (payload) => {
      if (alive && payload.slot === slot) {
        setData(payload);
        setCopied(false);
      }
    }).then((u) => {
      unlisten = u;
    });

    return () => {
      alive = false;
      unlisten?.();
    };
  }, [slot]);

  // Auto-size independent native card window to match editorial card height
  useEffect(() => {
    if (!isTauri() || !rootRef.current || !data) return;
    const el = rootRef.current;
    const pushSize = () => {
      const h = Math.ceil(el.getBoundingClientRect().height) + 4;
      if (h > 40) {
        void ipcInvoke('resize_card_window', { slot, height: h });
      }
    };
    const ro = new ResizeObserver(() => {
      if (resizeTimerRef.current) window.clearTimeout(resizeTimerRef.current);
      resizeTimerRef.current = window.setTimeout(pushSize, 45);
    });
    ro.observe(el);
    window.setTimeout(pushSize, 30);
    return () => {
      ro.disconnect();
      if (resizeTimerRef.current) window.clearTimeout(resizeTimerRef.current);
    };
  }, [data, slot]);

  if (!data) return null;

  const card = normalizeVisualCard(data.card, `Card ${slot + 1}`);
  const isDark = card.kind === 'code_diff';

  const handleFollowUp = (prompt: string) => {
    void ipcInvoke('summon_hud', { startLive: false, initialPrompt: prompt });
  };

  const handleCopy = () => {
    void navigator.clipboard?.writeText(serializeCardToText(card)).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    });
  };

  const renderBody = () => {
    switch (card.kind) {
      case 'takeaway':
        return <KeyTakeawayCard card={card} onAction={handleFollowUp} />;
      case 'diagram':
        return <DiagramCardView card={card} onFocusPoint={() => {}} />;
      case 'table':
        return <SmartTableCard card={card} />;
      case 'formula':
        return <InteractiveFormulaCard card={card} onFocusPoint={() => {}} />;
      case 'code_diff':
        return <CodeDiffCardView card={card} />;
      default: {
        const fallback = normalizeVisualCard(card, `Card ${slot + 1}`);
        return fallback.kind === 'takeaway'
          ? <KeyTakeawayCard card={fallback} onAction={handleFollowUp} />
          : null;
      }
    }
  };

  return (
    <main className="card-win-root">
      <article
        key={data.deck_id}
        ref={rootRef}
        className={`v-card card-win-shell is-card-enter ${isDark ? 'is-dark' : ''}`}
      >
        <header
          className="v-card-head"
          onPointerDown={(e) => {
            if ((e.target as HTMLElement).closest('button')) return;
            if (e.button === 0) startNativeDrag();
          }}
        >
          <span className="v-card-num">0{slot + 1}</span>
          <h3 className="v-card-title">{card.title}</h3>
          {data.checked_by_code && (slot === 0 || card.kind === 'formula' || card.kind === 'table') && (
            <span className="v-code-badge">✓ Code</span>
          )}
          {data.source === 'mcp' && slot === 0 && (
            <span className="v-mcp-badge">MCP</span>
          )}
          <button
            type="button"
            className="v-card-copy"
            aria-label="Copy card"
            title="Copy card as Markdown"
            onClick={handleCopy}
          >
            {copied ? '✓' : (
              <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
                <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
                <path d="M10.5 5.5V4a1.5 1.5 0 0 0-1.5-1.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5" />
              </svg>
            )}
          </button>
          <button
            type="button"
            className="v-close"
            aria-label="Dismiss card"
            onClick={() => void ipcInvoke('hide_card_slot', { slot })}
          >
            ×
          </button>
        </header>
        <div className="v-card-body">{renderBody()}</div>
      </article>
    </main>
  );
}
