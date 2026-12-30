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
  title?: string;
  label?: string;
  color?: string;
}

interface ScreenAnnotationsProps {
  items: ScreenAnnotation[];
  batchId: number;
}

const DEFAULT_COLOR = '#FF4D1C';

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

function estimatePlaqueDims(text: string, title?: string): { w: number; h: number } {
  const longest = Math.max(title?.length ?? 0, Math.min(text.length, 34));
  const w = clamp(longest * 7.2 + 30, 152, 268);
  const charsPerLine = Math.max(18, Math.floor((w - 26) / 6.7));
  const lines = Math.max(1, Math.ceil(text.length / charsPerLine));
  const h = (title ? 20 : 0) + lines * 16 + 22;
  return { w, h: clamp(h, 42, 136) };
}

/**
 * Click-through full-screen vector spatial annotation layer.
 * Draws crisp vermilion curved SVG arrows, callout plaques with glowing target rings,
 * floating on-screen explanation text, optical rings, highlight boxes, and numbered pins
 * directly over any open Windows app using normalized 0..1000 coordinates.
 */
export function ScreenAnnotations({ items, batchId }: ScreenAnnotationsProps) {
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
      <defs>
        <marker
          id={`koko-arrow-${batchId}`}
          viewBox="0 0 12 12"
          refX="9.5"
          refY="6"
          markerWidth="8.5"
          markerHeight="8.5"
          orient="auto-start-reverse"
        >
          <path d="M 1.5 1.5 L 10.5 6 L 1.5 10.5 z" fill={DEFAULT_COLOR} />
        </marker>
      </defs>

      {items.map((item, idx) => {
        const col = item.color || DEFAULT_COLOR;
        const x1 = px(item.x);
        const y1 = py(item.y);
        const delayStyle = { animationDelay: `${idx * 75}ms` };

        if (item.kind === 'callout') {
          const body = (item.label || item.title || '').slice(0, 200);
          const { w: pw, h: ph } = estimatePlaqueDims(body, item.title);
          const placeRight = x1 < vp.w * 0.56;
          const boxX = clamp(
            placeRight ? x1 + 66 : x1 - pw - 66,
            16,
            Math.max(16, vp.w - pw - 16)
          );
          const placeBelow = y1 < 118;
          const boxY = clamp(
            placeBelow ? y1 + 48 : y1 - ph * 0.5 - 24,
            18,
            Math.max(18, vp.h - ph - 108)
          );

          const startX = placeRight ? boxX : boxX + pw;
          const startY = boxY + ph * 0.5;
          // Target tip stopped cleanly at the edge of the target ring
          const dx = x1 - startX;
          const dy = y1 - startY;
          const dist = Math.hypot(dx, dy) || 1;
          const tipX = x1 - (dx / dist) * 16;
          const tipY = y1 - (dy / dist) * 16;
          const bend = Math.min(34, dist * 0.22);
          const cx = (startX + tipX) * 0.5 - (dy / dist) * (placeRight ? bend : -bend);
          const cy = (startY + tipY) * 0.5 + (dx / dist) * (placeRight ? bend : -bend);
          const pathD = `M ${startX.toFixed(1)} ${startY.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${tipX.toFixed(1)} ${tipY.toFixed(1)}`;

          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <circle cx={x1} cy={y1} r="17" fill="rgba(255, 77, 28, 0.14)" stroke={col} strokeWidth="1.2" strokeDasharray="3 3" />
              <circle cx={x1} cy={y1} r="9" fill="rgba(255, 77, 28, 0.12)" stroke={col} strokeWidth="2.4" />
              <circle cx={x1} cy={y1} r="3" fill={col} />
              <path d={pathD} fill="none" stroke="#11100E" strokeWidth="5" strokeLinecap="round" opacity="0.22" />
              <path
                d={pathD}
                className="annot-stroke"
                fill="none"
                stroke={col}
                strokeWidth="2.6"
                strokeLinecap="round"
                markerEnd={`url(#koko-arrow-${batchId})`}
              />
              <foreignObject x={boxX} y={boxY} width={pw} height={ph} style={{ overflow: 'visible' }}>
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
          const boxX = clamp(x1 - pw * 0.15, 16, Math.max(16, vp.w - pw - 16));
          const boxY = clamp(y1 - 12, 18, Math.max(18, vp.h - ph - 108));
          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <foreignObject x={boxX} y={boxY} width={pw} height={ph} style={{ overflow: 'visible' }}>
                <div className="annot-text-note">
                  {item.title && <div className="annot-plaque-title">{item.title}</div>}
                  <div className="annot-plaque-body">{body}</div>
                </div>
              </foreignObject>
            </g>
          );
        }

        if (item.kind === 'arrow') {
          const x2 = px(item.x2 ?? item.x + 80);
          const y2 = py(item.y2 ?? item.y + 40);
          const mx = (x1 + x2) * 0.5;
          const my = (y1 + y2) * 0.5;
          const dx = x2 - x1;
          const dy = y2 - y1;
          const len = Math.hypot(dx, dy) || 1;
          const bend = Math.min(36, len * 0.18);
          const cx = mx - (dy / len) * bend;
          const cy = my + (dx / len) * bend;
          const pathD = `M ${x1.toFixed(1)} ${y1.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${x2.toFixed(1)} ${y2.toFixed(1)}`;

          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <path d={pathD} fill="none" stroke="#11100E" strokeWidth="5.2" strokeLinecap="round" opacity="0.22" />
              <path
                d={pathD}
                className="annot-stroke"
                fill="none"
                stroke={col}
                strokeWidth="2.8"
                strokeLinecap="round"
                markerEnd={`url(#koko-arrow-${batchId})`}
              />
              <circle cx={x1} cy={y1} r="4" fill={col} stroke="#F7F3EA" strokeWidth="1.8" />
              {item.label && renderPill(x1, y1 - 30, item.label, col, 'dark')}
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
                fill="rgba(255, 77, 28, 0.08)"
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
                fill="rgba(255, 77, 28, 0.08)"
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
