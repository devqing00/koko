import { describe, expect, it } from 'vitest';
import { estimateQueriesForCredit, evalMathExpr, normalizeVisualCard, placeVisualCards } from './schema';

describe('evalMathExpr (zero-eval safe math parser)', () => {
  it('evaluates arithmetic, powers, functions, and variables accurately', () => {
    expect(evalMathExpr('2 + 3 * 4^2', {})).toBe(50);
    expect(evalMathExpr('36 * (renew - lock)', { renew: 29, lock: 12 })).toBe(612);
    expect(evalMathExpr('sqrt(x^2 + y^2)', { x: 3, y: 4 })).toBe(5);
    expect(evalMathExpr('100 * exp(-pi * z / sqrt(1 - z^2))', { z: 0.59 })).toBeCloseTo(10.08, 1);
  });

  it('rejects arbitrary identifier/injection attempts cleanly', () => {
    expect(() => evalMathExpr('alert(1)', {})).toThrow();
    expect(() => evalMathExpr('constructor', {})).toThrow();
  });
});

describe('placeVisualCards collision solver', () => {
  it('avoids overlapping the bottom capsule and anchor region', () => {
    const vp = { w: 1280, h: 800 };
    const capsule = { x: 320, y: 710, w: 640, h: 66 };
    const anchor = { x: 80, y: 120, w: 560, h: 320 };
    const pos = placeVisualCards(
      [
        { w: 340, h: 210 },
        { w: 340, h: 230 },
      ],
      vp,
      capsule,
      anchor
    );
    expect(pos).toHaveLength(2);
    for (const p of pos) {
      expect(p.x).toBeGreaterThanOrEqual(18);
      expect(p.y).toBeGreaterThanOrEqual(62);
      expect(p.y + 210).toBeLessThanOrEqual(vp.h);
    }
    // Second card should not sit identically atop first card
    expect(Math.hypot(pos[0].x - pos[1].x, pos[0].y - pos[1].y)).toBeGreaterThan(80);
  });
});

describe('normalizeVisualCard', () => {
  it('coerces loose LLM fields and downgrades empty diagrams cleanly', () => {
    const sum = normalizeVisualCard({ type: 'summary', heading: 'Renewal', points: ['12 mo lock', '30d opt-out'] });
    expect(sum.kind).toBe('takeaway');
    expect(sum.title).toBe('Renewal');
    if (sum.kind === 'takeaway') expect(sum.body).toContain('• 12 mo lock');

    const emptyDiag = normalizeVisualCard({ kind: 'diagram', title: 'Steps', nodes: [] }, 'Fallback');
    expect(emptyDiag.kind).toBe('takeaway');

    const inferredDiff = normalizeVisualCard({ title: 'Speed up', before: 'await a()', after: 'Promise.all([a()])' });
    expect(inferredDiff.kind).toBe('code_diff');

    const graphCard = normalizeVisualCard({
      kind: 'diagram',
      variant: 'graph',
      title: 'Pipeline',
      anchor_x: 340,
      anchor_y: 260,
      nodes: [
        { id: '1', label: 'Capture', detail: 'JPEG frame' },
        { id: '2', label: 'UIA Tree', detail: 'Native controls', highlight: true },
      ],
    });
    expect(graphCard.kind).toBe('diagram');
    if (graphCard.kind === 'diagram') {
      expect(graphCard.variant).toBe('graph');
      expect(graphCard.anchor_x).toBe(340);
      expect(graphCard.anchor_y).toBe(260);
    }

    const anchoredTakeaway = normalizeVisualCard({
      kind: 'takeaway',
      title: 'Auto-renew',
      body: 'Check 30d window',
      anchor_x: 1500,
      anchor_y: -20,
    });
    expect(anchoredTakeaway.anchor_x).toBe(1000);
    expect(anchoredTakeaway.anchor_y).toBe(0);
  });
});

describe('estimateQueriesForCredit', () => {
  it('shows massive runway for $80 credit on Gemini 3.5 Flash-Lite vs 4 Neon', () => {
    const saver = estimateQueriesForCredit(80, 'saver');
    const neon = estimateQueriesForCredit(80, 'deep');
    expect(saver).toBeGreaterThan(90_000);
    expect(saver).toBeGreaterThan(neon * 8);
  });
});
