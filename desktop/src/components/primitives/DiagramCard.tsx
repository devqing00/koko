import { useState } from 'react';
import type { DiagramCard } from '../../lib/schema';

interface Props {
  card: DiagramCard;
  onFocusPoint: (pt: { x: number; y: number } | null) => void;
}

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

  // Default: interactive `flow` (and `annotated` fallback with numbered pills)
  return (
    <div className="vk-diagram">
      <div className="vk-flow">
        {card.nodes.map((node, idx) => {
          const isActive = idx === activeIdx;
          return (
            <div key={node.id || idx} className="vk-flow-step">
              <button
                type="button"
                className={`vk-flow-node ${node.highlight ? 'is-hot' : ''} ${isActive ? 'is-picked' : ''}`}
                onClick={(e) => handleSelect(idx, e.currentTarget)}
                onMouseEnter={(e) => handleSelect(idx, e.currentTarget)}
              >
                <span className="vk-flow-num">{idx + 1}</span>
                <span>{node.label}</span>
              </button>
              {idx < card.nodes.length - 1 && (
                <svg width="16" height="12" viewBox="0 0 16 12" fill="none" className="vk-arrow" aria-hidden="true">
                  <path d="M1 6H14M14 6L10 2M14 6L10 10" stroke="#9C9486" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
              )}
            </div>
          );
        })}
      </div>
      {active && <p className="vk-node-detail">{active.detail}</p>}
    </div>
  );
}
