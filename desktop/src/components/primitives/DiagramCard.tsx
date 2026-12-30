import { useState } from 'react';
import type { DiagramCard } from '../../lib/schema';

interface Props {
  card: DiagramCard;
  onFocusPoint: (pt: { x: number; y: number } | null) => void;
}

function EdgeArrowHead({ x, y, angleDeg, color }: { x: number; y: number; angleDeg: number; color: string }) {
  return (
    <path
      d="M 0 0 L -7.8 -3.2 L -5.9 0 L -7.8 3.2 Z"
      transform={`translate(${x.toFixed(1)}, ${y.toFixed(1)}) rotate(${angleDeg.toFixed(1)})`}
      fill={color}
    />
  );
}

/**
 * Interactive vector diagram primitive (v2.5) supporting:
 *  - `bars` (latency/cost comparison bars)
 *  - `timeline` (SVG horizontal axis with generous 42..258 padding & alternating top/bottom labels)
 *  - `flow` / `graph` (46px tall wrapped foreignObject nodes — zero mid-word truncation — with tangent-aligned custom arrowheads)
 */
export function DiagramCardView({ card, onFocusPoint }: Props) {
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
    const xs = card.nodes.map((_, i) => (count === 1 ? 150 : 42 + (i * 216) / (count - 1)));
    const hiIdx = Math.max(0, card.nodes.findIndex((n) => n.highlight));
    return (
      <div className="vk-diagram">
        <svg viewBox="0 0 300 84" className="vk-svg" role="img" aria-label={card.title}>
          <line x1={xs[0]} y1="42" x2={xs[xs.length - 1]} y2="42" stroke="#11100E" strokeWidth="3" strokeLinecap="round" />
          <line x1={xs[0]} y1="42" x2={xs[hiIdx]} y2="42" stroke="#FF4D1C" strokeWidth="4" strokeLinecap="round" />
          {card.nodes.map((node, idx) => {
            const x = xs[idx];
            const isActive = idx === activeIdx;
            const hot = Boolean(node.highlight);
            const onTop = count >= 3 ? idx % 2 === 0 : hot;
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
                  cy="42"
                  r={isActive ? 9 : hot ? 7.5 : 6}
                  fill={hot ? '#FF4D1C' : '#11100E'}
                  stroke="#F7F3EA"
                  strokeWidth={isActive ? 2.5 : 1.5}
                />
                <text
                  x={x}
                  y={onTop ? '20' : '68'}
                  textAnchor={anchor}
                  fill={hot ? '#FF4D1C' : '#5A5449'}
                  fontFamily="JetBrains Mono"
                  fontSize="10.2"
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

  // Interactive SVG node-and-curved-arrow canvas for `flow` and `graph` (zero mid-word truncation)
  const nodes = card.nodes.slice(0, 6);
  const cols = nodes.length <= 2 ? nodes.length : nodes.length === 4 ? 2 : 3;
  const rows = Math.ceil(nodes.length / Math.max(1, cols));
  const boxW = cols === 2 ? 128 : 90;
  const boxH = 46;
  const gapX = cols === 2 ? 32 : 18;
  const gapY = 26;
  const padX = 10;
  const padY = 10;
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
        {layout.slice(0, -1).map((from, i) => {
          const to = layout[i + 1];
          const hotEdge = Boolean(from.node.highlight || to.node.highlight || i === activeIdx || i + 1 === activeIdx);
          const color = hotEdge ? '#FF4D1C' : '#9C9486';
          const sameRow = from.r === to.r;
          let pathD: string;
          let tipX: number;
          let tipY: number;
          let angleDeg: number;

          if (sameRow) {
            const goingRight = to.cx > from.cx;
            const x1 = goingRight ? from.x + boxW : from.x;
            tipX = goingRight ? to.x - 1 : to.x + boxW + 1;
            tipY = to.cy;
            const midX = (x1 + tipX) * 0.5;
            const bow = i % 2 === 0 ? -5 : 5;
            const cpY = from.cy + bow;
            angleDeg = (Math.atan2(tipY - cpY, tipX - midX) * 180) / Math.PI;
            const ux = Math.cos((angleDeg * Math.PI) / 180);
            const uy = Math.sin((angleDeg * Math.PI) / 180);
            pathD = `M ${x1.toFixed(1)} ${from.cy.toFixed(1)} Q ${midX.toFixed(1)} ${cpY.toFixed(1)} ${(tipX - ux * 3.5).toFixed(1)} ${(tipY - uy * 3.5).toFixed(1)}`;
          } else {
            const x1 = from.cx;
            const y1 = from.y + boxH;
            tipX = to.cx;
            tipY = to.y - 1;
            const midY = (y1 + tipY) * 0.5;
            angleDeg = (Math.atan2(tipY - midY, tipX - tipX) * 180) / Math.PI;
            pathD = `M ${x1.toFixed(1)} ${y1.toFixed(1)} C ${x1.toFixed(1)} ${midY.toFixed(1)}, ${tipX.toFixed(1)} ${midY.toFixed(1)}, ${tipX.toFixed(1)} ${(tipY - 3.5).toFixed(1)}`;
          }
          return (
            <g key={`edge-${i}`} className="vk-graph-edge">
              <path
                d={pathD}
                fill="none"
                stroke={color}
                strokeWidth={hotEdge ? 2 : 1.5}
                strokeLinecap="round"
              />
              <EdgeArrowHead x={tipX} y={tipY} angleDeg={angleDeg} color={color} />
            </g>
          );
        })}

        {layout.map(({ node, idx, x, y }) => {
          const hot = Boolean(node.highlight);
          const isActive = idx === activeIdx;
          const stepNum = String(idx + 1).padStart(2, '0');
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
              <foreignObject x={x + 5} y={y + 4} width={boxW - 10} height={boxH - 8}>
                <div
                  className={`vk-node-fo ${hot || isActive ? 'is-hot' : ''} ${cols === 3 ? 'is-compact' : ''}`}
                  title={node.label}
                >
                  <span className="vk-node-step">{stepNum}</span>
                  <span className="vk-node-fo-label">{node.label}</span>
                </div>
              </foreignObject>
            </g>
          );
        })}
      </svg>
      {active && <p className="vk-node-detail">{active.detail}</p>}
    </div>
  );
}
