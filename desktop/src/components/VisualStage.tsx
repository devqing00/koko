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
  const [vpSize, setVpSize] = useState<{ w: number; h: number }>(() => ({
    w: typeof window === 'undefined' ? 1280 : window.innerWidth,
    h: typeof window === 'undefined' ? 800 : window.innerHeight,
  }));
  const dragRef = useRef<{ idx: number; sx: number; sy: number; ox: number; oy: number } | null>(null);

  useLayoutEffect(() => {
    const onResize = () => setVpSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  useLayoutEffect(() => {
    const els = Array.from(stageRef.current?.querySelectorAll<HTMLElement>('.v-card') ?? []);
    const sizes = els.map((el) => ({ w: el.offsetWidth || 336, h: el.offsetHeight || 200 }));
    const vp = vpSize;
    const avoidRect = dockRect ?? { x: vp.w - 420, y: vp.h - 76, w: 392, h: 48 };
    if (layout === 'right-stack') {
      // Right margin stays clear of centered HUD down the full screen height at >=1280px;
      // overflow cards spill cleanly into the left column below the mock window without overlapping.
      const gap = 14;
      const top = 66;
      const bottomEdge = vp.h - 16;
      const out: { x: number; y: number }[] = [];
      let yRight = top;
      const rightX = Math.max(18, vp.w - 18 - (sizes[0]?.w || 336));
      const rightClearOfHud = rightX >= avoidRect.x + avoidRect.w + 8;
      const rightLimit = rightClearOfHud ? bottomEdge : Math.min(bottomEdge, avoidRect.y - 16);
      let yLeft = deck.anchorRect ? Math.min(deck.anchorRect.y + deck.anchorRect.h + 18, vp.h - 210) : top;
      const leftX = 18;

      for (const s of sizes) {
        const curRightX = Math.max(18, vp.w - 18 - s.w);
        if (yRight + s.h <= rightLimit || out.length === 0) {
          out.push({ x: curRightX, y: yRight });
          yRight += s.h + gap;
        } else {
          // If left column would overflow below bottomEdge, shift up from bottom so cards never stack atop each other
          const prevLeftBottom = yLeft;
          const maxTop = bottomEdge - s.h;
          const placedY = Math.max(top, Math.min(prevLeftBottom, maxTop));
          if (out.length > 0 && prevLeftBottom > maxTop) {
            // Stack upward gently inside left column starting from top if two cards spill
            const leftSpillIdx = out.filter((p) => p.x === leftX).length;
            if (leftSpillIdx > 0) {
              out.push({ x: leftX, y: Math.max(top, top + leftSpillIdx * (s.h + gap)) });
              yLeft = Math.max(top, top + (leftSpillIdx + 1) * (s.h + gap));
              continue;
            }
          }
          out.push({ x: leftX, y: placedY });
          yLeft = placedY + s.h + gap;
        }
      }
      setPositions(out);
    } else {
      setPositions(placeVisualCards(sizes, vp, avoidRect, deck.anchorRect));
    }
    setOffsets(deck.cards.map(() => ({ x: 0, y: 0 })));
    setDismissed(deck.cards.map(() => false));
  }, [deck.id, vpSize.w, vpSize.h, dockRect?.w, dockRect?.x, dockRect?.y]);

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
