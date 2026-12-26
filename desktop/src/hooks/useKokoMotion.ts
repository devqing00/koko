import { useCallback, useEffect, useRef, useState, type MutableRefObject, type PointerEvent } from 'react';
import type { HitRect } from '../lib/schema';

export type DockMode = 'orb' | 'bar' | 'live';
export type DockedEdge = 'left' | 'right' | null;

const STORE_KEY = 'koko_dock_anchor_v3';
const MARGIN = 16;
const EDGE_MAGNET_PX = 22;
const PEEK_RADIUS_PX = 86;

export function dockDimensions(mode: DockMode): { w: number; h: number } {
  if (mode === 'orb') return { w: 50, h: 50 };
  if (mode === 'live') return { w: 256, h: 42 };
  return { w: Math.min(392, typeof window !== 'undefined' ? window.innerWidth - 28 : 392), h: 42 };
}

function clampPos(x: number, y: number, mode: DockMode, allowBezelTuck = false): { x: number; y: number } {
  const { w, h } = dockDimensions(mode);
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
  const minX = allowBezelTuck && mode === 'orb' ? -24 : MARGIN;
  const maxX = allowBezelTuck && mode === 'orb' ? vw - w + 24 : vw - w - MARGIN;
  return {
    x: Math.max(minX, Math.min(maxX, x)),
    y: Math.max(MARGIN, Math.min(vh - h - MARGIN, y)),
  };
}

function tuckedX(edge: 'left' | 'right', vw: number): number {
  // Tuck ~46% of the 50px orb cleanly into the screen bezel
  return edge === 'left' ? -23 : vw - 27;
}

function peekX(edge: 'left' | 'right', vw: number): number {
  return edge === 'left' ? 12 : vw - 62;
}

function loadInitial(mode: DockMode): { x: number; y: number; edge: DockedEdge } {
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
  const { w, h } = dockDimensions(mode);
  try {
    const raw = localStorage.getItem(STORE_KEY);
    if (raw) {
      const p = JSON.parse(raw) as { x: number; y: number; edge?: DockedEdge };
      if (Number.isFinite(p.x) && Number.isFinite(p.y)) {
        const edge: DockedEdge = mode === 'orb' && (p.edge === 'left' || p.edge === 'right') ? p.edge : null;
        if (edge) {
          return { x: tuckedX(edge, vw), y: clampPos(p.x, p.y, mode, true).y, edge };
        }
        return { ...clampPos(p.x, p.y, mode), edge: null };
      }
    }
  } catch {
    // ignore storage errors
  }
  return { ...clampPos(vw - w - 26, vh - h - 26, mode), edge: null };
}

/**
 * Zero-lag 2D critically-damped spring controller with Magnetic Edge-Docking & Proximity Peek:
 *  - Mutates `dockRef.current.style.transform` directly inside RAF -> ZERO React re-renders during drag/glide!
 *  - Dragging the 50px Orb within 22px of the left/right screen edge magnetically tucks it halfway into the bezel.
 *  - When the global Windows cursor comes within 86px, Koko springs out to greet you and tucks back after 1.2s away.
 */
export function useKokoMotion(
  mode: DockMode,
  gazeRef?: MutableRefObject<{ x: number; y: number } | null>,
  onEdgePeek?: () => void,
  onSettle?: () => void
) {
  const initialRef = useRef<{ x: number; y: number; edge: DockedEdge } | null>(null);
  if (!initialRef.current) {
    initialRef.current = loadInitial(mode);
  }

  const dockRef = useRef<HTMLDivElement | null>(null);
  const posRef = useRef({ x: initialRef.current.x, y: initialRef.current.y, vx: 0, vy: 0 });
  const targetRef = useRef({ x: initialRef.current.x, y: initialRef.current.y });
  const dockedEdgeRef = useRef<DockedEdge>(initialRef.current.edge);
  const peekingRef = useRef(false);
  const awaySinceRef = useRef<number | null>(null);

  const [dockedEdge, setDockedEdge] = useState<DockedEdge>(initialRef.current.edge);
  const [peeking, setPeeking] = useState(false);
  const [settledRect, setSettledRect] = useState<HitRect>(() => {
    const dims = dockDimensions(mode);
    return { x: initialRef.current!.x, y: initialRef.current!.y, w: dims.w, h: dims.h };
  });

  const dragRef = useRef<{
    active: boolean;
    moved: boolean;
    pointerId: number;
    sx: number;
    sy: number;
    ox: number;
    oy: number;
  } | null>(null);
  const rafRef = useRef<number | null>(null);
  const lastModeRef = useRef<DockMode>(mode);
  const onSettleRef = useRef(onSettle);
  const onEdgePeekRef = useRef(onEdgePeek);
  onSettleRef.current = onSettle;
  onEdgePeekRef.current = onEdgePeek;

  const applyTransform = useCallback((x: number, y: number, tilt: number) => {
    const el = dockRef.current;
    if (!el) return;
    el.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0) rotate(${tilt.toFixed(2)}deg)`;
  }, []);

  const stopLoop = useCallback(() => {
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
  }, []);

  const ensureLoop = useCallback(() => {
    if (rafRef.current !== null) return;
    let last = performance.now();
    const tick = (now: number) => {
      const dt = Math.min(0.032, Math.max(0.004, (now - last) / 1000));
      last = now;
      const p = posRef.current;
      const t = targetRef.current;
      const stiffness = dragRef.current?.active ? 540 : 225;
      const damping = dragRef.current?.active ? 40 : 27;

      const ax = (t.x - p.x) * stiffness - p.vx * damping;
      const ay = (t.y - p.y) * stiffness - p.vy * damping;
      p.vx += ax * dt;
      p.vy += ay * dt;
      p.x += p.vx * dt;
      p.y += p.vy * dt;

      const tilt = Math.max(-8.5, Math.min(8.5, p.vx * 0.011));
      applyTransform(p.x, p.y, tilt);

      const settled =
        !dragRef.current?.active &&
        Math.abs(t.x - p.x) < 0.35 &&
        Math.abs(t.y - p.y) < 0.35 &&
        Math.hypot(p.vx, p.vy) < 4;

      if (settled) {
        p.x = t.x;
        p.y = t.y;
        p.vx = 0;
        p.vy = 0;
        applyTransform(p.x, p.y, 0);
        rafRef.current = null;
        const dims = dockDimensions(lastModeRef.current);
        setSettledRect({ x: p.x, y: p.y, w: dims.w, h: dims.h });
        onSettleRef.current?.();
        return;
      }
      rafRef.current = requestAnimationFrame(tick);
    };
    rafRef.current = requestAnimationFrame(tick);
  }, [applyTransform]);

  // Apply initial DOM transform once dockRef mounts
  useEffect(() => {
    applyTransform(posRef.current.x, posRef.current.y, 0);
  }, [applyTransform]);

  const persist = useCallback((x: number, y: number, edge: DockedEdge) => {
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify({ x: Math.round(x), y: Math.round(y), edge }));
    } catch {
      // ignore
    }
  }, []);

  const glideTo = useCallback(
    (tx: number, ty: number, targetMode?: DockMode) => {
      const m = targetMode ?? mode;
      dockedEdgeRef.current = null;
      peekingRef.current = false;
      setDockedEdge(null);
      setPeeking(false);
      const c = clampPos(tx, ty, m, false);
      targetRef.current = c;
      ensureLoop();
    },
    [mode, ensureLoop]
  );

  const dockToEdge = useCallback(
    (edge: 'left' | 'right') => {
      const vw = window.innerWidth;
      dockedEdgeRef.current = edge;
      peekingRef.current = false;
      setDockedEdge(edge);
      setPeeking(false);
      const cy = clampPos(posRef.current.x, posRef.current.y, 'orb', true).y;
      targetRef.current = { x: tuckedX(edge, vw), y: cy };
      persist(targetRef.current.x, cy, edge);
      ensureLoop();
    },
    [ensureLoop, persist]
  );

  // Preserve anchor & untuck cleanly when morphing Orb <-> Bar <-> Live
  useEffect(() => {
    const prevMode = lastModeRef.current;
    if (prevMode !== mode) {
      const prevW = dockDimensions(prevMode).w;
      const nextW = dockDimensions(mode).w;
      const vw = window.innerWidth;

      if (mode !== 'orb' && dockedEdgeRef.current) {
        const edge = dockedEdgeRef.current;
        const nextX = edge === 'left' ? MARGIN : vw - nextW - MARGIN;
        targetRef.current = clampPos(nextX, targetRef.current.y, mode, false);
        peekingRef.current = false;
        setPeeking(false);
      } else if (mode === 'orb' && dockedEdgeRef.current) {
        targetRef.current = {
          x: tuckedX(dockedEdgeRef.current, vw),
          y: clampPos(targetRef.current.x, targetRef.current.y, 'orb', true).y,
        };
      } else {
        const centerX = targetRef.current.x + prevW * 0.5;
        const nextX =
          centerX > vw * 0.6
            ? targetRef.current.x + (prevW - nextW)
            : centerX < vw * 0.4
              ? targetRef.current.x
              : centerX - nextW * 0.5;
        targetRef.current = clampPos(nextX, targetRef.current.y, mode, false);
      }

      lastModeRef.current = mode;
      ensureLoop();
    }
  }, [mode, ensureLoop]);

  // Proactive Proximity Peek: when tucked into screen bezel in Orb mode, spring out as cursor approaches!
  useEffect(() => {
    if (mode !== 'orb' || !dockedEdge || !gazeRef) return;
    const id = window.setInterval(() => {
      if (dragRef.current?.active) return;
      const g = gazeRef.current;
      if (!g) return;
      const vw = window.innerWidth;
      const orbCx = posRef.current.x + 25;
      const orbCy = posRef.current.y + 25;
      const dist = Math.hypot(g.x - orbCx, g.y - orbCy);
      const now = performance.now();

      if (dist <= PEEK_RADIUS_PX) {
        awaySinceRef.current = null;
        if (!peekingRef.current) {
          peekingRef.current = true;
          setPeeking(true);
          targetRef.current = { x: peekX(dockedEdge, vw), y: posRef.current.y };
          onEdgePeekRef.current?.();
          ensureLoop();
        }
      } else if (peekingRef.current) {
        if (awaySinceRef.current === null) {
          awaySinceRef.current = now;
        } else if (now - awaySinceRef.current > 1200) {
          peekingRef.current = false;
          awaySinceRef.current = null;
          setPeeking(false);
          targetRef.current = { x: tuckedX(dockedEdge, vw), y: posRef.current.y };
          ensureLoop();
        }
      }
    }, 80);

    return () => window.clearInterval(id);
  }, [mode, dockedEdge, gazeRef, ensureLoop]);

  // Clamp cleanly on viewport resize
  useEffect(() => {
    const onResize = () => {
      const vw = window.innerWidth;
      if (mode === 'orb' && dockedEdgeRef.current) {
        const tx = peekingRef.current
          ? peekX(dockedEdgeRef.current, vw)
          : tuckedX(dockedEdgeRef.current, vw);
        targetRef.current = {
          x: tx,
          y: clampPos(tx, targetRef.current.y, 'orb', true).y,
        };
      } else {
        targetRef.current = clampPos(targetRef.current.x, targetRef.current.y, mode, false);
      }
      ensureLoop();
    };
    window.addEventListener('resize', onResize, { passive: true });
    return () => {
      window.removeEventListener('resize', onResize);
      stopLoop();
    };
  }, [mode, ensureLoop, stopLoop]);

  const glideBesideRect = useCallback(
    (rect: HitRect) => {
      const { w, h } = dockDimensions(mode);
      const vw = window.innerWidth;
      const preferRightX = rect.x + rect.w + 18;
      const preferLeftX = rect.x - w - 18;
      const tx = preferRightX + w + MARGIN <= vw ? preferRightX : preferLeftX >= MARGIN ? preferLeftX : vw - w - MARGIN;
      const ty = rect.y + rect.h - h;
      glideTo(tx, ty);
    },
    [mode, glideTo]
  );

  const bindDrag = useCallback(
    (onTap?: () => void) => ({
      onPointerDown: (e: PointerEvent<HTMLElement>) => {
        if (e.button !== 0 && e.pointerType === 'mouse') return;
        e.currentTarget.setPointerCapture(e.pointerId);
        dragRef.current = {
          active: true,
          moved: false,
          pointerId: e.pointerId,
          sx: e.clientX,
          sy: e.clientY,
          ox: posRef.current.x,
          oy: posRef.current.y,
        };
      },
      onPointerMove: (e: PointerEvent<HTMLElement>) => {
        const d = dragRef.current;
        if (!d || !d.active || d.pointerId !== e.pointerId) return;
        const dx = e.clientX - d.sx;
        const dy = e.clientY - d.sy;
        if (!d.moved && Math.hypot(dx, dy) > 5) {
          d.moved = true;
          dockRef.current?.classList.add('is-dragging');
        }
        if (d.moved) {
          const c = clampPos(d.ox + dx, d.oy + dy, mode, mode === 'orb');
          targetRef.current = c;
          ensureLoop();
        }
      },
      onPointerUp: (e: PointerEvent<HTMLElement>) => {
        const d = dragRef.current;
        if (!d || d.pointerId !== e.pointerId) return;
        const wasMoved = d.moved;
        dragRef.current = null;
        dockRef.current?.classList.remove('is-dragging');
        if (wasMoved) {
          const vw = window.innerWidth;
          if (mode === 'orb') {
            // Magnetic Edge-Docking if dropped within 22px of left or right screen bezel!
            if (targetRef.current.x <= EDGE_MAGNET_PX) {
              dockedEdgeRef.current = 'left';
              peekingRef.current = false;
              setDockedEdge('left');
              setPeeking(false);
              targetRef.current = { x: tuckedX('left', vw), y: targetRef.current.y };
            } else if (targetRef.current.x + 50 >= vw - EDGE_MAGNET_PX) {
              dockedEdgeRef.current = 'right';
              peekingRef.current = false;
              setDockedEdge('right');
              setPeeking(false);
              targetRef.current = { x: tuckedX('right', vw), y: targetRef.current.y };
            } else {
              dockedEdgeRef.current = null;
              peekingRef.current = false;
              setDockedEdge(null);
              setPeeking(false);
              targetRef.current = clampPos(targetRef.current.x, targetRef.current.y, 'orb', false);
            }
          }
          persist(targetRef.current.x, targetRef.current.y, dockedEdgeRef.current);
          ensureLoop();
        } else {
          onTap?.();
        }
      },
      onPointerCancel: () => {
        dragRef.current = null;
        dockRef.current?.classList.remove('is-dragging');
        ensureLoop();
      },
    }),
    [mode, ensureLoop, persist]
  );

  return {
    dockRef,
    dockRect: settledRect,
    dockedEdge,
    peeking,
    glideTo,
    glideBesideRect,
    dockToEdge,
    bindDrag,
  };
}
