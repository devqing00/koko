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
      // Spatial placement honoring card.anchor_x/anchor_y (0..1000) when present;
      // unanchored cards cleanly fill the right column and spill to the left below the mock window.
      const gap = 14;
      const top = 66;
      const bottomEdge = vp.h - 16;
      const minX = 18;
      const out: { x: number; y: number }[] = [];
      const placed: { x: number; y: number; w: number; h: number }[] = [];
      const overlaps = (
        a: { x: number; y: number; w: number; h: number },
        b: { x: number; y: number; w: number; h: number }
      ) =>
        a.x < b.x + b.w + gap &&
        a.x + a.w + gap > b.x &&
        a.y < b.y + b.h + gap &&
        a.y + a.h + gap > b.y;

      let yRight = top;
      const rightX0 = Math.max(minX, vp.w - 18 - (sizes[0]?.w || 336));
      const rightClearOfHud = rightX0 >= avoidRect.x + avoidRect.w + 8;
      const rightLimit = rightClearOfHud ? bottomEdge : Math.min(bottomEdge, avoidRect.y - 16);
      let yLeft = deck.anchorRect ? Math.min(deck.anchorRect.y + deck.anchorRect.h + 18, vp.h - 210) : top;

      for (let i = 0; i < sizes.length; i++) {
        const s = sizes[i];
        const card = deck.cards[i];
        const maxX = Math.max(minX, vp.w - 18 - s.w);
        const maxY = Math.max(top, bottomEdge - s.h);

        if (card?.anchor_x != null && card?.anchor_y != null && Number.isFinite(card.anchor_x) && Number.isFinite(card.anchor_y)) {
          const ax = (Math.max(0, Math.min(1000, card.anchor_x)) / 1000) * vp.w;
          const ay = (Math.max(0, Math.min(1000, card.anchor_y)) / 1000) * vp.h;
          const preferRight = ax + 48 + s.w <= vp.w - 18;
          const rX = Math.max(minX, Math.min(maxX, ax + 48));
          const lX = Math.max(minX, Math.min(maxX, ax - s.w - 48));
          const baseY = Math.max(top, Math.min(maxY, ay - s.h * 0.5));
          const cands = [
            { x: preferRight ? rX : lX, y: baseY },
            { x: preferRight ? lX : rX, y: baseY },
            { x: preferRight ? rX : lX, y: Math.max(top, Math.min(maxY, baseY - 120)) },
            { x: maxX, y: top },
            { x: minX, y: Math.max(top, Math.min(maxY, yLeft)) },
          ];
          const chosen =
            cands.find((c) => {
              const box = { x: c.x, y: c.y, w: s.w, h: s.h };
              return !overlaps(box, avoidRect) && placed.every((p) => !overlaps(box, p));
            }) ?? { x: maxX, y: baseY };
          out.push(chosen);
          placed.push({ x: chosen.x, y: chosen.y, w: s.w, h: s.h });
          continue;
        }

        const curRightX = maxX;
        let cand = { x: curRightX, y: yRight };
        if (yRight + s.h <= rightLimit || out.length === 0) {
          for (let k = 0; k < 4; k++) {
            const hit = placed.find((p) => overlaps({ x: cand.x, y: cand.y, w: s.w, h: s.h }, p));
            if (!hit) break;
            if (hit.y + hit.h + gap + s.h <= rightLimit) cand.y = hit.y + hit.h + gap;
            else {
              cand = { x: minX, y: Math.max(top, Math.min(maxY, yLeft)) };
              break;
            }
          }
          if (cand.x === curRightX) yRight = cand.y + s.h + gap;
          else yLeft = cand.y + s.h + gap;
          out.push(cand);
          placed.push({ x: cand.x, y: cand.y, w: s.w, h: s.h });
        } else {
          const placedY = Math.max(top, Math.min(yLeft, maxY));
          cand = { x: minX, y: placedY };
          const leftSpillIdx = out.filter((p) => p.x === minX).length;
          if (leftSpillIdx > 0 && yLeft > maxY) {
            cand.y = Math.max(top, Math.min(maxY, top + leftSpillIdx * (s.h + gap)));
          }
          yLeft = cand.y + s.h + gap;
          out.push(cand);
          placed.push({ x: cand.x, y: cand.y, w: s.w, h: s.h });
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
