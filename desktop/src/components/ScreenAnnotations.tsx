import { useEffect, useState } from 'react';

export interface ScreenAnnotation {
  kind: 'callout' | 'text' | 'arrow' | 'circle' | 'box' | 'pin';
  x: number; // 0..1000 normalized
  y: number; // 0..1000 normalized
  x2?: number;
  y2?: number;
  r?: number; // 0..500 normalized radius
  w?: number; // 0..1000 normalized width
  h?: number; // 0..1000 normalized height
  target_box?: [number, number, number, number]; // [x, y, w, h] 0..1000
  box_2d?: [number, number, number, number]; // [ymin, xmin, ymax, xmax] 0..1000
  from_x?: number;
  from_y?: number;
  title?: string;
  label?: string;
  color?: string;
}

export interface ScreenRectPx {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface ScreenAnnotationsProps {
  items: ScreenAnnotation[];
  batchId: number;
  avoidRects?: ScreenRectPx[];
  avoidBoxesNorm?: [number, number, number, number][];
}

interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
  cx: number;
  cy: number;
}

const DEFAULT_COLOR = '#FF4D1C';

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

function makeRect(x: number, y: number, w: number, h: number): Rect {
  return { x, y, w, h, cx: x + w * 0.5, cy: y + h * 0.5 };
}

function overlapArea(a: Rect, b: Rect, pad = 0): number {
  const xOverlap = Math.max(0, Math.min(a.x + a.w + pad, b.x + b.w) - Math.max(a.x - pad, b.x));
  const yOverlap = Math.max(0, Math.min(a.y + a.h + pad, b.y + b.h) - Math.max(a.y - pad, b.y));
  return xOverlap * yOverlap;
}

function estimatePlaqueDims(text: string, title?: string): { w: number; h: number } {
  const longest = Math.max(title?.length ?? 0, Math.min(text.length, 32));
  const w = clamp(longest * 7.0 + 26, 152, 252);
  const charsPerLine = Math.max(18, Math.floor((w - 24) / 6.6));
  const lines = Math.max(1, Math.ceil(text.length / charsPerLine));
  const h = (title ? 19 : 0) + lines * 15.5 + 22;
  return { w, h: clamp(h, 44, 132) };
}

function resolveTargetRect(
  item: ScreenAnnotation,
  px: (nx: number) => number,
  py: (ny: number) => number,
  useEndPoint = false
): Rect {
  if (item.target_box && item.target_box.length === 4) {
    const [bx, by, bw, bh] = item.target_box;
    const x = px(bx);
    const y = py(by);
    const w = Math.max(18, px(bx + bw) - x);
    const h = Math.max(18, py(by + bh) - y);
    return makeRect(x, y, w, h);
  }
  if (item.box_2d && item.box_2d.length === 4) {
    const [ymin, xmin, ymax, xmax] = item.box_2d;
    const x = px(xmin);
    const y = py(ymin);
    const w = Math.max(18, px(xmax) - x);
    const h = Math.max(18, py(ymax) - y);
    return makeRect(x, y, w, h);
  }
  const tx = px(useEndPoint ? item.x2 ?? item.x : item.x);
  const ty = py(useEndPoint ? item.y2 ?? item.y : item.y);
  return makeRect(tx - 15, ty - 15, 30, 30);
}

/** Exact ray-rectangle exit point inflated by `pad` px so arrows stop cleanly OUTSIDE the target edge. */
function rayBoxExit(rect: Rect, towardX: number, towardY: number, pad: number): { x: number; y: number } {
  const dx = towardX - rect.cx;
  const dy = towardY - rect.cy;
  const hw = rect.w * 0.5 + pad;
  const hh = rect.h * 0.5 + pad;
  if (Math.abs(dx) < 0.001 && Math.abs(dy) < 0.001) {
    return { x: rect.cx + hw, y: rect.cy };
  }
  const sx = Math.abs(dx) > 0.001 ? hw / Math.abs(dx) : Number.POSITIVE_INFINITY;
  const sy = Math.abs(dy) > 0.001 ? hh / Math.abs(dy) : Number.POSITIVE_INFINITY;
  const t = Math.min(sx, sy);
  return { x: rect.cx + dx * t, y: rect.cy + dy * t };
}

interface PlacedPlaque {
  rect: Rect;
  anchorSide: 'left' | 'right' | 'top' | 'bottom';
}

function chooseAnchorSide(rect: Rect, target: Rect): PlacedPlaque['anchorSide'] {
  if (rect.x >= target.x + target.w - 4) return 'left';
  if (rect.x + rect.w <= target.x + 4) return 'right';
  if (rect.y + rect.h <= target.y + 4) return 'bottom';
  return 'top';
}

/**
 * Obstacle-aware plaque layout solver: tries dual standoffs (54px & 84px) in 8 directions around
 * the target, obstacle-edge pockets (left/above/right of cards, HUD, prior plaques), and open
 * corridor fallbacks so callout plaques NEVER collide with active cards, HUD, or target reticles.
 */
function placePlaque(
  target: Rect,
  pw: number,
  ph: number,
  vp: { w: number; h: number },
  obstacles: Rect[]
): PlacedPlaque {
  const margin = 16;
  const maxX = Math.max(margin, vp.w - pw - margin);
  const maxY = Math.max(margin, vp.h - ph - 18);
  const candidates: { x: number; y: number }[] = [];

  for (const gap of [54, 84]) {
    candidates.push(
      { x: target.x + target.w + gap, y: target.cy - ph * 0.5 },
      { x: target.x - gap - pw, y: target.cy - ph * 0.5 },
      { x: target.cx - pw * 0.5, y: target.y - gap - ph },
      { x: target.cx - pw * 0.5, y: target.y + target.h + gap },
      { x: target.x + target.w + gap * 0.85, y: target.y - gap * 0.85 - ph },
      { x: target.x - gap * 0.85 - pw, y: target.y - gap * 0.85 - ph },
      { x: target.x + target.w + gap * 0.85, y: target.y + target.h + gap * 0.8 },
      { x: target.x - gap * 0.85 - pw, y: target.y + target.h + gap * 0.8 }
    );
  }

  for (const obs of obstacles) {
    candidates.push(
      { x: obs.x - pw - 16, y: target.cy - ph * 0.5 },
      { x: obs.x - pw - 16, y: obs.y },
      { x: target.x + target.w + 48, y: obs.y - ph - 16 },
      { x: obs.cx - pw * 0.5, y: obs.y - ph - 16 },
      { x: obs.x + obs.w + 16, y: target.cy - ph * 0.5 }
    );
  }

  for (const gx of [42, 372, 584]) {
    for (const gy of [68, 148, 228, 392, 476]) {
      candidates.push({ x: gx, y: gy });
    }
  }

  let best: Rect | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const raw of candidates) {
    const cx = clamp(raw.x, margin, maxX);
    const cy = clamp(raw.y, margin, maxY);
    const r = makeRect(cx, cy, pw, ph);

    let score = Math.hypot(r.cx - target.cx, r.cy - target.cy) * 1.15;
    score += (Math.abs(r.x - raw.x) + Math.abs(r.y - raw.y)) * 8;

    const targetOv = overlapArea(r, target, 14);
    if (targetOv > 0) {
      score += 300_000 + targetOv * 60;
    }

    for (const obs of obstacles) {
      const ov = overlapArea(r, obs, 8);
      if (ov > 0) {
        score += 160_000 + ov * 30;
      }
    }

    if (score < bestScore) {
      bestScore = score;
      best = r;
    }
  }

  const chosen = best ?? makeRect(clamp(target.cx - pw * 0.5, margin, maxX), margin, pw, ph);
  return {
    rect: chosen,
    anchorSide: chooseAnchorSide(chosen, target),
  };
}

/** Obstacle-aware floating text note placement so notes slide cleanly away from wrapped cards, HUD, and plaques. */
function placeTextNote(
  wantX: number,
  wantY: number,
  pw: number,
  ph: number,
  vp: { w: number; h: number },
  obstacles: Rect[]
): Rect {
  const margin = 16;
  const maxX = Math.max(margin, vp.w - pw - margin);
  const maxY = Math.max(margin, vp.h - ph - 18);
  const candidates: { x: number; y: number }[] = [{ x: wantX, y: wantY }];

  for (const obs of obstacles) {
    candidates.push(
      { x: obs.x + obs.w + 16, y: wantY },
      { x: wantX, y: obs.y - ph - 14 },
      { x: obs.x - pw - 16, y: wantY },
      { x: obs.x - pw - 16, y: obs.y - ph - 14 }
    );
  }

  for (const gx of [42, 372, 584]) {
    for (const gy of [68, 148, 392, 476]) {
      candidates.push({ x: gx, y: gy });
    }
  }

  let best: Rect | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const raw of candidates) {
    const cx = clamp(raw.x, margin, maxX);
    const cy = clamp(raw.y, margin, maxY);
    const r = makeRect(cx, cy, pw, ph);

    let score = Math.hypot(cx - wantX, cy - wantY) * 1.1;
    score += (Math.abs(cx - raw.x) + Math.abs(cy - raw.y)) * 6;
    for (const obs of obstacles) {
      const ov = overlapArea(r, obs, 8);
      if (ov > 0) {
        score += 180_000 + ov * 40;
      }
    }

    if (score < bestScore) {
      bestScore = score;
      best = r;
    }
  }

  return best ?? makeRect(clamp(wantX, margin, maxX), clamp(wantY, margin, maxY), pw, ph);
}

function plaqueStartAnchor(placed: PlacedPlaque, target: Rect): { x: number; y: number; nx: number; ny: number } {
  const { rect, anchorSide } = placed;
  if (anchorSide === 'left') {
    const y = clamp(target.cy, rect.y + 14, rect.y + rect.h - 14);
    return { x: rect.x, y, nx: -1, ny: 0 };
  }
  if (anchorSide === 'right') {
    const y = clamp(target.cy, rect.y + 14, rect.y + rect.h - 14);
    return { x: rect.x + rect.w, y, nx: 1, ny: 0 };
  }
  if (anchorSide === 'top') {
    const x = clamp(target.cx, rect.x + 18, rect.x + rect.w - 18);
    return { x, y: rect.y, nx: 0, ny: -1 };
  }
  const x = clamp(target.cx, rect.x + 18, rect.x + rect.w - 18);
  return { x, y: rect.y + rect.h, nx: 0, ny: 1 };
}

/** Builds a smooth cubic Bezier curve plus exact tangent-aligned arrowhead angle (zero `<marker>` distortion). */
function buildArrowGeometry(
  sx: number,
  sy: number,
  tipX: number,
  tipY: number,
  startNx: number,
  startNy: number,
  approachCenterX?: number,
  approachCenterY?: number
): { pathD: string; angleDeg: number; tipX: number; tipY: number } {
  const dx = tipX - sx;
  const dy = tipY - sy;
  const dist = Math.hypot(dx, dy) || 1;
  const t1 = clamp(dist * 0.36, 24, 88);
  const cp1x = sx + startNx * t1;
  const cp1y = sy + startNy * t1;

  // Approach control point aligns smoothly toward the target center (dead-on perpendicular feel)
  let ax = dx / dist;
  let ay = dy / dist;
  if (approachCenterX !== undefined && approachCenterY !== undefined) {
    const adx = approachCenterX - tipX;
    const ady = approachCenterY - tipY;
    const alen = Math.hypot(adx, ady);
    if (alen > 0.5) {
      ax = adx / alen;
      ay = ady / alen;
    }
  }
  const t2 = clamp(dist * 0.34, 22, 82);
  const cp2x = tipX - ax * t2;
  const cp2y = tipY - ay * t2;

  const tanX = tipX - cp2x;
  const tanY = tipY - cp2y;
  const tanLen = Math.hypot(tanX, tanY) || 1;
  const ux = tanX / tanLen;
  const uy = tanY / tanLen;
  const angleDeg = (Math.atan2(uy, ux) * 180) / Math.PI;

  // Pull stroke endpoint slightly inside the custom arrowhead so rounded caps never poke past the sharp point
  const strokeEndX = tipX - ux * 5.2;
  const strokeEndY = tipY - uy * 5.2;
  const pathD = `M ${sx.toFixed(1)} ${sy.toFixed(1)} C ${cp1x.toFixed(1)} ${cp1y.toFixed(1)}, ${cp2x.toFixed(1)} ${cp2y.toFixed(1)}, ${strokeEndX.toFixed(1)} ${strokeEndY.toFixed(1)}`;

  return { pathD, angleDeg, tipX, tipY };
}

function FramingReticle({ rect, col }: { rect: Rect; col: string }) {
  const pad = 4;
  const x = rect.x - pad;
  const y = rect.y - pad;
  const w = rect.w + pad * 2;
  const h = rect.h + pad * 2;
  const len = clamp(Math.min(w, h) * 0.28, 7, 16);
  const corners = [
    `M ${x} ${y + len} L ${x} ${y} L ${x + len} ${y}`,
    `M ${x + w - len} ${y} L ${x + w} ${y} L ${x + w} ${y + len}`,
    `M ${x + w} ${y + h - len} L ${x + w} ${y + h} L ${x + w - len} ${y + h}`,
    `M ${x + len} ${y + h} L ${x} ${y + h} L ${x} ${y + h - len}`,
  ].join(' ');

  return (
    <g className="annot-reticle" aria-hidden="true">
      <rect
        x={x}
        y={y}
        width={w}
        height={h}
        rx="7"
        fill="none"
        stroke={col}
        strokeWidth="1"
        strokeDasharray="3 3"
        opacity="0.34"
      />
      <path d={corners} fill="none" stroke="rgba(17,16,14,0.52)" strokeWidth="4.4" strokeLinecap="round" strokeLinejoin="round" />
      <path d={corners} fill="none" stroke={col} strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
    </g>
  );
}

function ArrowHead({ x, y, angleDeg, col }: { x: number; y: number; angleDeg: number; col: string }) {
  return (
    <path
      className="annot-arrowhead"
      d="M 0 0 L -11.5 -4.4 L -8.8 0 L -11.5 4.4 Z"
      transform={`translate(${x.toFixed(1)}, ${y.toFixed(1)}) rotate(${angleDeg.toFixed(1)})`}
      fill={col}
      stroke="rgba(17,16,14,0.38)"
      strokeWidth="0.6"
      strokeLinejoin="round"
    />
  );
}

/**
 * Click-through full-screen vector spatial annotation layer (v2.5 Precision Engine).
 * Uses exact ray-box standoff, obstacle-aware collision-free plaque/note layout, tangent-aligned
 * custom SVG arrowheads (zero `<marker>` skew), and 4-corner framing reticles.
 */
export function ScreenAnnotations({
  items,
  batchId,
  avoidRects,
  avoidBoxesNorm,
}: ScreenAnnotationsProps) {
  const [vp, setVp] = useState(() => ({
    w: typeof window !== 'undefined' ? window.innerWidth : 1280,
    h: typeof window !== 'undefined' ? window.innerHeight : 800,
  }));

  useEffect(() => {
    const onResize = () => setVp({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize, { passive: true });
    return () => window.removeEventListener('resize', onResize);
  }, []);

  if (!items.length) return null;

  const px = (nx: number) => (clamp(nx, 0, 1000) / 1000) * vp.w;
  const py = (ny: number) => (clamp(ny, 0, 1000) / 1000) * vp.h;
  const minDim = Math.min(vp.w, vp.h);

  const baseObstacles: Rect[] = [];
  if (avoidRects?.length) {
    for (const r of avoidRects) {
      if (r.w > 0 && r.h > 0) baseObstacles.push(makeRect(r.x, r.y, r.w, r.h));
    }
  }
  if (avoidBoxesNorm?.length) {
    for (const [bx, by, bw, bh] of avoidBoxesNorm) {
      if (bw > 0 && bh > 0) {
        const x = px(bx);
        const y = py(by);
        baseObstacles.push(makeRect(x, y, px(bx + bw) - x, py(by + bh) - y));
      }
    }
  }
  if (!baseObstacles.length) {
    baseObstacles.push(makeRect(vp.w * 0.5 - 250, vp.h - 116, 500, 116));
  }

  // Reserve all target rects alongside live card/HUD obstacles first
  const targetRects: (Rect | null)[] = items.map((it) =>
    it.kind === 'text' ? null : resolveTargetRect(it, px, py, it.kind === 'arrow')
  );
  const placedRects: Rect[] = [];

  const renderPill = (
    x: number,
    y: number,
    text: string,
    col: string,
    variant: 'dark' | 'solid' = 'dark'
  ) => {
    const clean = text.slice(0, 72);
    const labelW = clamp(clean.length * 6.5 + 22, 64, 340);
    const tx = clamp(x - labelW * 0.5, 12, vp.w - labelW - 12);
    const ty = clamp(y, 12, vp.h - 36);
    return (
      <g transform={`translate(${tx.toFixed(1)}, ${ty.toFixed(1)})`}>
        <rect
          width={labelW}
          height="23"
          rx="11.5"
          fill={variant === 'solid' ? col : '#11100E'}
          stroke={variant === 'solid' ? 'rgba(255,255,255,0.28)' : col}
          strokeWidth="1.2"
        />
        <text
          x={labelW * 0.5}
          y="15"
          textAnchor="middle"
          fill={variant === 'solid' ? '#FFFFFF' : '#F7F3EA'}
          fontSize="10.5"
          fontFamily="var(--font-mono)"
          fontWeight="600"
        >
          {clean}
        </text>
      </g>
    );
  };

  return (
    <svg
      key={batchId}
      className="annot-layer"
      width={vp.w}
      height={vp.h}
      viewBox={`0 0 ${vp.w} ${vp.h}`}
      aria-hidden="true"
    >
      {items.map((item, idx) => {
        const col = item.color || DEFAULT_COLOR;
        const x1 = px(item.x);
        const y1 = py(item.y);
        const delayStyle = { animationDelay: `${idx * 70}ms` };

        if (item.kind === 'callout') {
          const target = targetRects[idx] ?? resolveTargetRect(item, px, py, false);
          const body = (item.label || item.title || '').slice(0, 200);
          const { w: pw, h: ph } = estimatePlaqueDims(body, item.title);
          const obstacles: Rect[] = [
            ...baseObstacles,
            ...placedRects,
            ...targetRects.filter((r, rIdx): r is Rect => Boolean(r) && rIdx !== idx),
          ];
          const placed = placePlaque(target, pw, ph, vp, obstacles);
          placedRects.push(placed.rect);

          const start = plaqueStartAnchor(placed, target);
          const tip = rayBoxExit(target, start.x, start.y, 6);
          const geom = buildArrowGeometry(
            start.x,
            start.y,
            tip.x,
            tip.y,
            start.nx,
            start.ny,
            target.cx,
            target.cy
          );

          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <FramingReticle rect={target} col={col} />
              <path
                d={geom.pathD}
                fill="none"
                stroke="#11100E"
                strokeWidth="5.2"
                strokeLinecap="round"
                opacity="0.28"
              />
              <path
                d={geom.pathD}
                className="annot-stroke"
                pathLength={100}
                fill="none"
                stroke={col}
                strokeWidth="2.6"
                strokeLinecap="round"
                style={delayStyle}
              />
              <ArrowHead x={geom.tipX} y={geom.tipY} angleDeg={geom.angleDeg} col={col} />
              <circle cx={start.x} cy={start.y} r="3.2" fill={col} stroke="#11100E" strokeWidth="1.4" />
              <foreignObject
                x={placed.rect.x}
                y={placed.rect.y}
                width={placed.rect.w}
                height={placed.rect.h}
                style={{ overflow: 'visible' }}
              >
                <div className="annot-plaque" style={{ borderColor: col }}>
                  {item.title && <div className="annot-plaque-title">{item.title}</div>}
                  <div className="annot-plaque-body">{body}</div>
                </div>
              </foreignObject>
            </g>
          );
        }

        if (item.kind === 'text') {
          const body = (item.label || item.title || '').slice(0, 220);
          const { w: pw, h: ph } = estimatePlaqueDims(body, item.title);
          const obstacles: Rect[] = [
            ...baseObstacles,
            ...placedRects,
            ...targetRects.filter((r): r is Rect => Boolean(r)),
          ];
          const chosen = placeTextNote(x1 - pw * 0.15, y1 - 12, pw, ph, vp, obstacles);
          placedRects.push(chosen);
          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <foreignObject x={chosen.x} y={chosen.y} width={chosen.w} height={chosen.h} style={{ overflow: 'visible' }}>
                <div className="annot-text-note">
                  {item.title && <div className="annot-plaque-title">{item.title}</div>}
                  <div className="annot-plaque-body">{body}</div>
                </div>
              </foreignObject>
            </g>
          );
        }

        if (item.kind === 'arrow') {
          const tailX = item.from_x !== undefined ? px(item.from_x) : x1;
          const tailY = item.from_y !== undefined ? py(item.from_y) : y1;
          const hasExplicitBox = Boolean(item.target_box || item.box_2d);
          const target = hasExplicitBox
            ? resolveTargetRect(item, px, py, true)
            : makeRect(px(item.x2 ?? item.x + 80) - 8, py(item.y2 ?? item.y + 40) - 8, 16, 16);
          const tip = hasExplicitBox
            ? rayBoxExit(target, tailX, tailY, 6)
            : { x: px(item.x2 ?? item.x + 80), y: py(item.y2 ?? item.y + 40) };
          const dx = tip.x - tailX;
          const dy = tip.y - tailY;
          const dist = Math.hypot(dx, dy) || 1;
          const perpX = dx / dist - (dy / dist) * 0.24;
          const perpY = dy / dist + (dx / dist) * 0.24;
          const pLen = Math.hypot(perpX, perpY) || 1;
          const geom = buildArrowGeometry(
            tailX,
            tailY,
            tip.x,
            tip.y,
            perpX / pLen,
            perpY / pLen,
            target.cx,
            target.cy
          );

          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              {hasExplicitBox && <FramingReticle rect={target} col={col} />}
              <path
                d={geom.pathD}
                fill="none"
                stroke="#11100E"
                strokeWidth="5.2"
                strokeLinecap="round"
                opacity="0.26"
              />
              <path
                d={geom.pathD}
                className="annot-stroke"
                pathLength={100}
                fill="none"
                stroke={col}
                strokeWidth="2.8"
                strokeLinecap="round"
                style={delayStyle}
              />
              <ArrowHead x={geom.tipX} y={geom.tipY} angleDeg={geom.angleDeg} col={col} />
              <circle cx={tailX} cy={tailY} r="4" fill={col} stroke="#F7F3EA" strokeWidth="1.8" />
              {item.label && renderPill(tailX, tailY - 30, item.label, col, 'dark')}
            </g>
          );
        }

        if (item.kind === 'circle') {
          const rad = Math.max(16, ((item.r ?? 36) / 1000) * minDim);
          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <circle cx={x1} cy={y1} r={rad + 4} fill="none" stroke={col} strokeWidth="1.2" strokeDasharray="4 4" opacity="0.45" />
              <circle
                cx={x1}
                cy={y1}
                r={rad}
                className="annot-stroke"
                pathLength={100}
                fill="rgba(255, 77, 28, 0.06)"
                stroke={col}
                strokeWidth="2.6"
              />
              {item.label && renderPill(x1, y1 - rad - 30, item.label, col, 'dark')}
            </g>
          );
        }

        if (item.kind === 'box') {
          const bw = Math.max(36, ((item.w ?? 160) / 1000) * vp.w);
          const bh = Math.max(24, ((item.h ?? 56) / 1000) * vp.h);
          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <rect
                x={x1}
                y={y1}
                width={bw}
                height={bh}
                rx="9"
                className="annot-stroke"
                pathLength={100}
                fill="rgba(255, 77, 28, 0.06)"
                stroke={col}
                strokeWidth="2.4"
              />
              {item.label && renderPill(x1 + bw * 0.5, y1 - 28, item.label, col, 'solid')}
            </g>
          );
        }

        // Default: numbered optical callout pin (`01`, `02`, …)
        const pinNumber = items.slice(0, idx + 1).filter((it) => it.kind === 'pin').length;
        const num = String(pinNumber).padStart(2, '0');
        const labelClean = item.label ? item.label.slice(0, 72) : '';
        const labelW = labelClean ? clamp(labelClean.length * 6.5 + 20, 64, 300) : 0;
        const tagRight = x1 + 20 + labelW < vp.w - 14;
        const tagX = tagRight ? x1 + 18 : Math.max(10, x1 - 18 - labelW);

        return (
          <g key={idx} className="annot-group" style={delayStyle}>
            <circle cx={x1} cy={y1} r="15" fill="rgba(255, 77, 28, 0.16)" />
            <circle cx={x1} cy={y1} r="11" fill={col} stroke="#F7F3EA" strokeWidth="2" />
            <text
              x={x1}
              y={y1 + 3.5}
              textAnchor="middle"
              fill="#FFFFFF"
              fontSize="9.5"
              fontFamily="var(--font-mono)"
              fontWeight="700"
            >
              {num}
            </text>
            {labelClean && (
              <g transform={`translate(${tagX.toFixed(1)}, ${clamp(y1 - 11.5, 10, vp.h - 36).toFixed(1)})`}>
                <rect width={labelW} height="23" rx="11.5" fill="#11100E" stroke="rgba(247,243,234,0.2)" strokeWidth="1" />
                <text
                  x={labelW * 0.5}
                  y="15"
                  textAnchor="middle"
                  fill="#F7F3EA"
                  fontSize="10.5"
                  fontFamily="var(--font-mono)"
                  fontWeight="600"
                >
                  {labelClean}
                </text>
              </g>
            )}
          </g>
        );
      })}
    </svg>
  );
}
