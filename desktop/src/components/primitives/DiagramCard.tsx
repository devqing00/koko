import { useId, useState } from 'react';
import type { DiagramCard } from '../../lib/schema';

interface Props {
  card: DiagramCard;
  onFocusPoint: (pt: { x: number; y: number } | null) => void;
}

/**
 * Interactive vector diagram primitive supporting:
 *  - `bars` (latency/cost comparison bars)
 *  - `timeline` (SVG horizontal axis with active cutoff highlight)
 *  - `flow` / `graph` (crisp SVG node-and-curved-arrow architecture canvas)
 */
export function DiagramCardView({ card, onFocusPoint }: Props) {
  const arrowId = useId().replace(/:/g, '');
  const defaultIdx = Math.max(
    0,
    card.nodes.findIndex((n) => n.highlight)
  );
  const [activeIdx, setActiveIdx] = useState(defaultIdx);
  const active = card.nodes[activeIdx] || card.nodes[0];

  const handleSelect = (idx: number, el: EventTarget & Element) => {
    setActiveIdx(idx);
    const r = el.getBoundingClientRect();
    onFocusPoint({ x: r.left + r.width * 0.5, y: r.top + r.height * 0.5 });
  };

  if (card.variant === 'bars') {
    const maxVal = Math.max(1, ...card.nodes.map((n) => Math.abs(Number(n.value) || 0)));
    return (
      <div className="vk-diagram">
        <div className="vk-bars">
          {card.nodes.map((node, idx) => {
            const val = Number(node.value) || 0;
            const pct = Math.max(8, Math.round((Math.abs(val) / maxVal) * 100));
            const isActive = idx === activeIdx;
            return (
              <button
                key={node.id || idx}
                type="button"
                className={`vk-bar-row ${node.highlight ? 'is-hot' : ''} ${isActive ? 'is-picked' : ''}`}
                onClick={(e) => handleSelect(idx, e.currentTarget)}
                onMouseEnter={(e) => handleSelect(idx, e.currentTarget)}
              >
                <span className="vk-bar-label">{node.label}</span>
                <span className="vk-bar-track">
                  <i style={{ width: `${pct}%` }} />
                </span>
                <b className="vk-bar-val">{val >= 1000 ? `${(val / 1000).toFixed(2)}s` : `${val}ms`}</b>
              </button>
            );
          })}
        </div>
        {active && <p className="vk-node-detail">{active.detail}</p>}
      </div>
    );
  }

  if (card.variant === 'timeline') {
    const count = Math.max(1, card.nodes.length);
    const xs = card.nodes.map((_, i) => (count === 1 ? 150 : 34 + (i * 232) / (count - 1)));
    const hiIdx = Math.max(0, card.nodes.findIndex((n) => n.highlight));
    return (
      <div className="vk-diagram">
        <svg viewBox="0 0 300 76" className="vk-svg" role="img" aria-label={card.title}>
          <line x1={xs[0]} y1="36" x2={xs[xs.length - 1]} y2="36" stroke="#11100E" strokeWidth="3" strokeLinecap="round" />
          <line x1={xs[0]} y1="36" x2={xs[hiIdx]} y2="36" stroke="#FF4D1C" strokeWidth="4" strokeLinecap="round" />
          {card.nodes.map((node, idx) => {
            const x = xs[idx];
            const isActive = idx === activeIdx;
            const hot = Boolean(node.highlight);
            const anchor = idx === 0 ? 'start' : idx === count - 1 ? 'end' : 'middle';
            return (
              <g
                key={node.id || idx}
                className="vk-pin"
                onClick={(e) => handleSelect(idx, e.currentTarget)}
                onMouseEnter={(e) => handleSelect(idx, e.currentTarget)}
              >
                <circle
                  cx={x}
                  cy="36"
                  r={isActive ? 9 : hot ? 7.5 : 6}
                  fill={hot ? '#FF4D1C' : '#11100E'}
                  stroke="#F7F3EA"
                  strokeWidth={isActive ? 2.5 : 1.5}
                />
                <text
                  x={x}
                  y={hot ? '17' : '61'}
                  textAnchor={anchor}
                  fill={hot ? '#FF4D1C' : '#5A5449'}
                  fontFamily="JetBrains Mono"
                  fontSize="10.5"
                  fontWeight={hot ? '700' : '600'}
                >
                  {node.label}
                </text>
              </g>
            );
          })}
        </svg>
        {active && <p className="vk-node-detail">{active.detail}</p>}
      </div>
    );
  }

  // Interactive SVG node-and-curved-arrow canvas for `flow` and `graph` (plus `annotated` fallback)
  const nodes = card.nodes.slice(0, 6);
  const cols = nodes.length <= 2 ? nodes.length : nodes.length === 4 ? 2 : 3;
  const rows = Math.ceil(nodes.length / Math.max(1, cols));
  const boxW = cols === 2 ? 122 : 86;
  const boxH = 38;
  const gapX = cols === 2 ? 32 : 16;
  const gapY = 26;
  const padX = 12;
  const padY = 12;
  const svgW = padX * 2 + cols * boxW + Math.max(0, cols - 1) * gapX;
  const svgH = padY * 2 + rows * boxH + Math.max(0, rows - 1) * gapY;

  const layout = nodes.map((node, idx) => {
    const r = Math.floor(idx / cols);
    const rawC = idx % cols;
    // Snake row order for multi-row graphs so arrows stay short and readable
    const c = r % 2 === 1 ? cols - 1 - rawC : rawC;
    const x = padX + c * (boxW + gapX);
    const y = padY + r * (boxH + gapY);
    return { node, idx, r, c, x, y, cx: x + boxW * 0.5, cy: y + boxH * 0.5 };
  });

  return (
    <div className="vk-diagram">
      <svg viewBox={`0 0 ${svgW} ${svgH}`} className="vk-graph-svg" role="img" aria-label={card.title}>
        <defs>
          <marker
            id={`vk-arr-${arrowId}`}
            viewBox="0 0 10 10"
            refX="8.5"
            refY="5"
            markerWidth="6.5"
            markerHeight="6.5"
            orient="auto-start-reverse"
          >
            <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" fill="#FF4D1C" />
          </marker>
          <marker
            id={`vk-arr-dim-${arrowId}`}
            viewBox="0 0 10 10"
            refX="8.5"
            refY="5"
            markerWidth="6.5"
            markerHeight="6.5"
            orient="auto-start-reverse"
          >
            <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" fill="#9C9486" />
          </marker>
        </defs>

        {layout.slice(0, -1).map((from, i) => {
          const to = layout[i + 1];
          const hotEdge = Boolean(from.node.highlight || to.node.highlight || i === activeIdx || i + 1 === activeIdx);
          const sameRow = from.r === to.r;
          let pathD: string;
          if (sameRow) {
            const goingRight = to.cx > from.cx;
            const x1 = goingRight ? from.x + boxW : from.x;
            const x2 = goingRight ? to.x : to.x + boxW;
            const midX = (x1 + x2) * 0.5;
            const bow = i % 2 === 0 ? -5 : 5;
            pathD = `M ${x1} ${from.cy} Q ${midX} ${from.cy + bow} ${x2} ${to.cy}`;
          } else {
            const x1 = from.cx;
            const y1 = from.y + boxH;
            const x2 = to.cx;
            const y2 = to.y;
            const midY = (y1 + y2) * 0.5;
            pathD = `M ${x1} ${y1} C ${x1} ${midY}, ${x2} ${midY}, ${x2} ${y2}`;
          }
          return (
            <path
              key={`edge-${i}`}
              d={pathD}
              fill="none"
              stroke={hotEdge ? '#FF4D1C' : '#9C9486'}
              strokeWidth={hotEdge ? 2 : 1.5}
              strokeLinecap="round"
              markerEnd={`url(#${hotEdge ? `vk-arr-${arrowId}` : `vk-arr-dim-${arrowId}`})`}
              className="vk-graph-edge"
            />
          );
        })}

        {layout.map(({ node, idx, x, y, cx, cy }) => {
          const hot = Boolean(node.highlight);
          const isActive = idx === activeIdx;
          const maxChars = cols === 2 ? 15 : 11;
          const label = node.label.length > maxChars ? `${node.label.slice(0, maxChars - 1)}…` : node.label;
          return (
            <g
              key={node.id || idx}
              className={`vk-graph-node ${hot ? 'is-hot' : ''} ${isActive ? 'is-picked' : ''}`}
              onClick={(e) => handleSelect(idx, e.currentTarget)}
              onMouseEnter={(e) => handleSelect(idx, e.currentTarget)}
            >
              <rect
                x={x}
                y={y}
                width={boxW}
                height={boxH}
                rx="10"
                fill={hot || isActive ? '#FF4D1C' : '#EFEAE0'}
                stroke={hot || isActive ? '#11100E' : 'rgba(17,16,14,0.18)'}
                strokeWidth={isActive ? 2 : 1.2}
              />
              <text
                x={cx}
                y={cy + 3.5}
                textAnchor="middle"
                fill={hot || isActive ? '#FFFFFF' : '#11100E'}
                fontFamily="Bricolage Grotesque Variable, Bricolage Grotesque, system-ui, sans-serif"
                fontSize={cols === 2 ? '11.5' : '10.2'}
                fontWeight="700"
              >
                {label}
              </text>
            </g>
          );
        })}
      </svg>
      {active && <p className="vk-node-detail">{active.detail}</p>}
    </div>
  );
}
