import { useRef, useState, type PointerEvent } from 'react';
import type { HitRect } from '../lib/schema';

interface LassoOverlayProps {
  active: boolean;
  onComplete: (rect: HitRect) => void;
  onCancel: () => void;
  onGazeMove: (pt: { x: number; y: number }) => void;
}

export function LassoOverlay({ active, onComplete, onCancel, onGazeMove }: LassoOverlayProps) {
  const originRef = useRef<{ x: number; y: number } | null>(null);
  const [rect, setRect] = useState<HitRect | null>(null);

  if (!active) return null;

  const toRect = (x: number, y: number): HitRect => {
    const o = originRef.current!;
    return {
      x: Math.min(o.x, x),
      y: Math.min(o.y, y),
      w: Math.abs(x - o.x),
      h: Math.abs(y - o.y),
    };
  };

  const handleDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 && e.pointerType === 'mouse') return;
    e.currentTarget.setPointerCapture(e.pointerId);
    originRef.current = { x: e.clientX, y: e.clientY };
    setRect({ x: e.clientX, y: e.clientY, w: 0, h: 0 });
    onGazeMove({ x: e.clientX, y: e.clientY });
  };

  const handleMove = (e: PointerEvent<HTMLDivElement>) => {
    onGazeMove({ x: e.clientX, y: e.clientY });
    if (!originRef.current) return;
    setRect(toRect(e.clientX, e.clientY));
  };

  const handleUp = (e: PointerEvent<HTMLDivElement>) => {
    if (!originRef.current) return;
    const final = toRect(e.clientX, e.clientY);
    originRef.current = null;
    setRect(null);
    if (final.w >= 24 && final.h >= 24) {
      onComplete(final);
    } else {
      onCancel();
    }
  };

  return (
    <div
      className="lasso-overlay"
      data-hit="true"
      onPointerDown={handleDown}
      onPointerMove={handleMove}
      onPointerUp={handleUp}
      onPointerCancel={onCancel}
    >
      <div className="lasso-hint" data-hit="true">
        <span>Drag a box around anything on screen</span>
        <button type="button" onClick={onCancel}>Esc</button>
      </div>
      {rect && rect.w > 4 && rect.h > 4 && (
        <div
          className="lasso-marquee"
          style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h }}
        >
          <span className="lm-c tl" />
          <span className="lm-c tr" />
          <span className="lm-c bl" />
          <span className="lm-c br" />
        </div>
      )}
    </div>
  );
}
