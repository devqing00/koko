import { useEffect, useState } from 'react';

export interface ScreenAnnotation {
  kind: 'arrow' | 'circle' | 'box' | 'pin';
  x: number; // 0..1000 normalized
  y: number; // 0..1000 normalized
  x2?: number;
  y2?: number;
  r?: number; // 0..500 normalized radius
  w?: number; // 0..1000 normalized width
  h?: number; // 0..1000 normalized height
  label?: string;
  color?: string;
}

interface ScreenAnnotationsProps {
  items: ScreenAnnotation[];
  batchId: number;
}

const DEFAULT_COLOR = '#FF4D1C';

/**
 * Click-through full-screen vector spatial annotation layer.
 * Draws crisp vermilion curved arrows, optical rings, highlight frames, and numbered pins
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

  const px = (nx: number) => (Math.max(0, Math.min(1000, nx)) / 1000) * vp.w;
  const py = (ny: number) => (Math.max(0, Math.min(1000, ny)) / 1000) * vp.h;
  const minDim = Math.min(vp.w, vp.h);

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
        const delayStyle = { animationDelay: `${idx * 85}ms` };

        if (item.kind === 'arrow') {
          const x2 = px(item.x2 ?? item.x + 80);
          const y2 = py(item.y2 ?? item.y + 40);
          const mx = (x1 + x2) * 0.5;
          const my = (y1 + y2) * 0.5;
          const dx = x2 - x1;
          const dy = y2 - y1;
          const len = Math.hypot(dx, dy) || 1;
          // Gentle editorial curve offset perpendicular to chord
          const bend = Math.min(36, len * 0.18);
          const cx = mx - (dy / len) * bend;
          const cy = my + (dx / len) * bend;
          const pathD = `M ${x1.toFixed(1)} ${y1.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${x2.toFixed(1)} ${y2.toFixed(1)}`;
          const labelW = item.label ? Math.min(220, item.label.length * 6.8 + 20) : 0;

          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <path
                d={pathD}
                fill="none"
                stroke="#11100E"
                strokeWidth="5.2"
                strokeLinecap="round"
                opacity="0.22"
              />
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
              {item.label && (
                <g transform={`translate(${Math.max(12, Math.min(vp.w - labelW - 12, x1 - labelW * 0.5))}, ${Math.max(12, y1 - 30)})`}>
                  <rect width={labelW} height="22" rx="11" fill="#11100E" stroke={col} strokeWidth="1.2" />
                  <text
                    x={labelW * 0.5}
                    y="14.5"
                    textAnchor="middle"
                    fill="#F7F3EA"
                    fontSize="10.5"
                    fontFamily="var(--font-mono)"
                    fontWeight="600"
                  >
                    {item.label.slice(0, 30)}
                  </text>
                </g>
              )}
            </g>
          );
        }

        if (item.kind === 'circle') {
          const rad = Math.max(16, ((item.r ?? 36) / 1000) * minDim);
          const labelW = item.label ? Math.min(220, item.label.length * 6.8 + 20) : 0;
          return (
            <g key={idx} className="annot-group" style={delayStyle}>
              <circle
                cx={x1}
                cy={y1}
                r={rad + 4}
                fill="none"
                stroke={col}
                strokeWidth="1.2"
                strokeDasharray="4 4"
                opacity="0.45"
              />
              <circle
                cx={x1}
                cy={y1}
                r={rad}
                className="annot-stroke"
                fill="rgba(255, 77, 28, 0.08)"
                stroke={col}
                strokeWidth="2.6"
              />
              {item.label && (
                <g transform={`translate(${Math.max(12, Math.min(vp.w - labelW - 12, x1 - labelW * 0.5))}, ${Math.max(12, y1 - rad - 30)})`}>
                  <rect width={labelW} height="22" rx="11" fill="#11100E" stroke={col} strokeWidth="1.2" />
                  <text
                    x={labelW * 0.5}
                    y="14.5"
                    textAnchor="middle"
                    fill="#F7F3EA"
                    fontSize="10.5"
                    fontFamily="var(--font-mono)"
                    fontWeight="600"
                  >
                    {item.label.slice(0, 30)}
                  </text>
                </g>
              )}
            </g>
          );
        }

        if (item.kind === 'box') {
          const bw = Math.max(36, ((item.w ?? 160) / 1000) * vp.w);
          const bh = Math.max(24, ((item.h ?? 56) / 1000) * vp.h);
          const labelW = item.label ? Math.min(220, item.label.length * 6.8 + 20) : 0;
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
              {item.label && (
                <g transform={`translate(${Math.max(12, Math.min(vp.w - labelW - 12, x1))}, ${Math.max(12, y1 - 26)})`}>
                  <rect width={labelW} height="21" rx="7" fill={col} />
                  <text
                    x={labelW * 0.5}
                    y="14"
                    textAnchor="middle"
                    fill="#FFFFFF"
                    fontSize="10.5"
                    fontFamily="var(--font-mono)"
                    fontWeight="700"
                  >
                    {item.label.slice(0, 30)}
                  </text>
                </g>
              )}
            </g>
          );
        }

        // Default: numbered optical callout pin (`01`, `02`, …)
        const pinNumber = items.slice(0, idx + 1).filter((it) => it.kind === 'pin').length;
        const num = String(pinNumber).padStart(2, '0');
        const labelW = item.label ? Math.min(220, item.label.length * 6.8 + 18) : 0;
        const tagRight = x1 + 20 + labelW < vp.w - 14;
        const tagX = tagRight ? x1 + 18 : x1 - 18 - labelW;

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
            {item.label && (
              <g transform={`translate(${Math.max(10, tagX)}, ${Math.max(10, y1 - 11)})`}>
                <rect width={labelW} height="22" rx="11" fill="#11100E" stroke="rgba(247,243,234,0.2)" strokeWidth="1" />
                <text
                  x={labelW * 0.5}
                  y="14.5"
                  textAnchor="middle"
                  fill="#F7F3EA"
                  fontSize="10.5"
                  fontFamily="var(--font-mono)"
                  fontWeight="600"
                >
                  {item.label.slice(0, 30)}
                </text>
              </g>
            )}
          </g>
        );
      })}
    </svg>
  );
}
