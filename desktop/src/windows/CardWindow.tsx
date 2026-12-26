import { useEffect, useRef, useState } from 'react';
import { KeyTakeawayCard } from '../components/primitives/KeyTakeawayCard';
import { DiagramCardView } from '../components/primitives/DiagramCard';
import { SmartTableCard } from '../components/primitives/SmartTableCard';
import { InteractiveFormulaCard } from '../components/primitives/InteractiveFormulaCard';
import { CodeDiffCardView } from '../components/primitives/CodeDiffCard';
import { ipcInvoke, ipcListen, isTauri, startNativeDrag } from '../lib/ipc';
import type { VisualCard } from '../lib/schema';

export interface CardSlotPayload {
  deck_id: string;
  slot: number;
  total: number;
  card: VisualCard;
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

export function CardWindow() {
  const slot = parseSlotFromHash();
  const [data, setData] = useState<CardSlotPayload | null>(null);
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

  const card = data.card;
  const isDark = card.kind === 'code_diff';

  const handleFollowUp = (prompt: string) => {
    void ipcInvoke('summon_hud', { startLive: false, initialPrompt: prompt });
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
    }
  };

  return (
    <main className="card-win-root">
      <article ref={rootRef} className={`v-card card-win-shell ${isDark ? 'is-dark' : ''}`}>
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
