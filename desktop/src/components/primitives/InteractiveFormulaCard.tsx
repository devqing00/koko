import { useMemo, useState } from 'react';
import { evalMathExpr, type FormulaCard } from '../../lib/schema';

interface Props {
  card: FormulaCard;
  onFocusPoint: (pt: { x: number; y: number } | null) => void;
}

export function InteractiveFormulaCard({ card, onFocusPoint }: Props) {
  const [vals, setVals] = useState<Record<string, number>>(() => {
    const init: Record<string, number> = {};
    for (const v of card.vars) init[v.name] = v.default;
    return init;
  });

  const currentVal = useMemo(() => {
    try {
      return evalMathExpr(card.expression, vals);
    } catch {
      return 0;
    }
  }, [card.expression, vals]);

  // Sweep the primary (first) variable to render a live 60fps SVG curve!
  const curve = useMemo(() => {
    const primary = card.vars[0];
    if (!primary) return null;
    const pts: { x: number; y: number; v: number }[] = [];
    const steps = 28;
    for (let i = 0; i <= steps; i++) {
      const v = primary.min + ((primary.max - primary.min) * i) / steps;
      const y = (() => {
        try {
          return evalMathExpr(card.expression, { ...vals, [primary.name]: v });
        } catch {
          return 0;
        }
      })();
      pts.push({ x: i / steps, y, v });
    }
    const minY = Math.min(...pts.map((p) => p.y));
    const maxY = Math.max(...pts.map((p) => p.y));
    const spanY = Math.max(0.0001, maxY - minY);
    const poly = pts
      .map((p) => `${(12 + p.x * 268).toFixed(1)},${(58 - ((p.y - minY) / spanY) * 46).toFixed(1)}`)
      .join(' ');
    const curFrac = (vals[primary.name] - primary.min) / Math.max(0.0001, primary.max - primary.min);
    const cx = 12 + curFrac * 268;
    const cy = 58 - ((currentVal - minY) / spanY) * 46;
    return { poly, cx, cy };
  }, [card.expression, card.vars, vals, currentVal]);

  const formatted =
    card.unit === '$'
      ? `$${Math.round(currentVal).toLocaleString()}`
      : `${currentVal.toFixed(currentVal >= 100 ? 1 : 2)}${card.unit ? ' ' + card.unit : ''}`;

  return (
    <div className="vk-formula">
      <div className="vk-formula-top">
        <span className="vk-formula-eq">{card.display}</span>
        <strong className="vk-formula-out">{formatted}</strong>
      </div>

      {curve && (
        <svg viewBox="0 0 292 68" className="vk-svg" aria-hidden="true">
          <line x1="12" y1="60" x2="280" y2="60" stroke="#11100E" strokeOpacity="0.16" strokeWidth="1.2" />
          <polyline points={curve.poly} fill="none" stroke="#FF4D1C" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx={curve.cx.toFixed(1)} cy={curve.cy.toFixed(1)} r="5" fill="#11100E" stroke="#F7F3EA" strokeWidth="1.6" />
        </svg>
      )}

      <div className="vk-sliders">
        {card.vars.map((v) => (
          <label key={v.name} className="vk-slider">
            <div className="vk-slider-head">
              <span>{v.label}</span>
              <b>{v.unit === '$' ? `$${vals[v.name]}` : `${vals[v.name]}${v.unit ? ' ' + v.unit : ''}`}</b>
            </div>
            <input
              type="range"
              min={v.min}
              max={v.max}
              step={v.step}
              value={vals[v.name]}
              onChange={(e) => {
                setVals((prev) => ({ ...prev, [v.name]: Number(e.target.value) }));
                const r = e.currentTarget.getBoundingClientRect();
                onFocusPoint({ x: r.left + r.width * 0.5, y: r.top });
              }}
            />
          </label>
        ))}
      </div>

      {card.note && <p className="vk-node-detail">{card.note}</p>}
    </div>
  );
}
