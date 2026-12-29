import { useLayoutEffect, useRef, useState, type PointerEvent } from 'react';
import { placeVisualCards, type VisualCard, type VisualDeck } from '../lib/schema';
import { KeyTakeawayCard } from './primitives/KeyTakeawayCard';
import { DiagramCardView } from './primitives/DiagramCard';
import { SmartTableCard } from './primitives/SmartTableCard';
import { InteractiveFormulaCard } from './primitives/InteractiveFormulaCard';
import { CodeDiffCardView } from './primitives/CodeDiffCard';

interface VisualStageProps {
  deck: VisualDeck;
  dockRect?: { x: number; y: number; w: number; h: number };
  layout?: 'auto' | 'right-stack';
  onAction: (prompt: string) => void;
  onFocusPoint: (pt: { x: number; y: number } | null) => void;
}

export function VisualStage({ deck, dockRect, layout = 'auto', onAction, onFocusPoint }: VisualStageProps) {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const [positions, setPositions] = useState<{ x: number; y: number }[]>(() =>
    deck.cards.map((_, i) => ({ x: 760, y: 74 + i * 210 }))
  );
  const [offsets, setOffsets] = useState<{ x: number; y: number }[]>(() =>
    deck.cards.map(() => ({ x: 0, y: 0 }))
  );
  const [dismissed, setDismissed] = useState<boolean[]>(() =>
    deck.cards.map(() => false)
  );
  const [topIdx, setTopIdx] = useState(-1);
  const dragRef = useRef<{ idx: number; sx: number; sy: number; ox: number; oy: number } | null>(null);

  useLayoutEffect(() => {
    const els = Array.from(stageRef.current?.querySelectorAll<HTMLElement>('.v-card') ?? []);
    const sizes = els.map((el) => ({ w: el.offsetWidth || 356, h: el.offsetHeight || 200 }));
    const vp = { w: window.innerWidth, h: window.innerHeight };
    const avoidRect = dockRect ?? { x: vp.w - 420, y: vp.h - 76, w: 392, h: 48 };
    if (layout === 'right-stack') {
      // Deterministic editorial stack: right column first, overflow aligns under the anchor window.
      const gap = 16;
      const top = 74;
      const limit = avoidRect.y - 24;
      const out: { x: number; y: number }[] = [];
      let yRight = top;
      let yLeft = deck.anchorRect ? deck.anchorRect.y + deck.anchorRect.h + 24 : top;
      for (const s of sizes) {
        if (yRight + s.h <= limit || out.length === 0) {
          out.push({ x: vp.w - 20 - s.w, y: yRight });
          yRight += s.h + gap;
        } else {
          out.push({ x: 20, y: Math.max(top, Math.min(yLeft, vp.h - s.h - 24)) });
          yLeft += s.h + gap;
        }
      }
      setPositions(out);
    } else {
      setPositions(placeVisualCards(sizes, vp, avoidRect, deck.anchorRect));
    }
    setOffsets(deck.cards.map(() => ({ x: 0, y: 0 })));
    setDismissed(deck.cards.map(() => false));
  }, [deck.id]);

  const startDrag = (idx: number) => (e: PointerEvent<HTMLDivElement>) => {
    if ((e.target as HTMLElement).closest('button')) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    setTopIdx(idx);
    dragRef.current = {
      idx,
      sx: e.clientX,
      sy: e.clientY,
      ox: offsets[idx]?.x ?? 0,
      oy: offsets[idx]?.y ?? 0,
    };
  };

  const moveDrag = (e: PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d) return;
    onFocusPoint({ x: e.clientX, y: e.clientY });
    setOffsets((prev) =>
      prev.map((o, i) => (i === d.idx ? { x: d.ox + e.clientX - d.sx, y: d.oy + e.clientY - d.sy } : o))
    );
  };

  const endDrag = () => {
    dragRef.current = null;
  };

  const renderCardBody = (card: VisualCard) => {
    switch (card.kind) {
      case 'takeaway':
        return <KeyTakeawayCard card={card} onAction={onAction} />;
      case 'diagram':
        return <DiagramCardView card={card} onFocusPoint={onFocusPoint} />;
      case 'table':
        return <SmartTableCard card={card} />;
      case 'formula':
        return <InteractiveFormulaCard card={card} onFocusPoint={onFocusPoint} />;
      case 'code_diff':
        return <CodeDiffCardView card={card} />;
    }
  };

  return (
    <div className="visual-stage" ref={stageRef}>
      {deck.cards.map((card, idx) => {
        if (dismissed[idx]) return null;
        const pos = positions[idx] ?? { x: 760, y: 74 + idx * 210 };
        const off = offsets[idx] ?? { x: 0, y: 0 };
        const isDark = card.kind === 'code_diff';

        return (
          <article
            key={`${deck.id}-${idx}`}
            data-hit="true"
            className={`v-card ${isDark ? 'is-dark' : ''}`}
            style={{
              left: pos.x,
              top: pos.y,
              transform: `translate(${off.x}px, ${off.y}px)`,
              zIndex: topIdx === idx ? 12 : 8 + idx,
              animationDelay: `${idx * 65}ms`,
            }}
            onPointerDown={() => setTopIdx(idx)}
          >
            <header
              className="v-card-head"
              onPointerDown={startDrag(idx)}
              onPointerMove={moveDrag}
              onPointerUp={endDrag}
              onPointerCancel={endDrag}
            >
              <span className="v-card-num">0{idx + 1}</span>
              <h3 className="v-card-title">{card.title}</h3>
              {deck.checked_by_code && (idx === 0 || card.kind === 'formula' || card.kind === 'table') && (
                <span className="v-code-badge">✓ Code</span>
              )}
              {deck.source === 'mcp' && idx === 0 && (
                <span className="v-mcp-badge">MCP</span>
              )}
              <button
                type="button"
                className="v-close"
                aria-label="Dismiss card"
                onClick={() => setDismissed((prev) => prev.map((d, i) => (i === idx ? true : d)))}
              >
                ×
              </button>
            </header>
            <div className="v-card-body">{renderCardBody(card)}</div>
          </article>
        );
      })}
    </div>
  );
}
