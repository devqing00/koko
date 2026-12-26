import { useEffect, useRef, type MutableRefObject } from 'react';
import type { EyeMood } from '../lib/schema';

interface KokoEyesProps {
  mood: EyeMood;
  gazeRef?: MutableRefObject<{ x: number; y: number } | null>;
  gazeTarget?: { x: number; y: number } | null;
  audioLevelRef?: MutableRefObject<number>;
  audioLevel?: number;
  bounceSignal?: number;
  size?: number;
  className?: string;
  title?: string;
}

const VERMILION = '#FF4D1C';
const INK = '#11100E';
const CREAM = '#F7F3EA';

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

/**
 * Zero-lag Living Optical Eyes (`◉ ◉`) with:
 *  - Ref-driven global gaze & audio level (ZERO React re-renders on cursor or voice!)
 *  - Cached bounding rect (re-read at most every 160ms instead of every 16ms frame!)
 *  - True 0% idle sleep: drops from 60fps RAF to 140ms wakeup when eyes are settled
 *  - Volume-preserving jelly squash-and-stretch spring physics (scaleX = 1 / sqrt(scaleY))
 */
export function KokoEyes({
  mood,
  gazeRef,
  gazeTarget = null,
  audioLevelRef,
  audioLevel = 0,
  bounceSignal = 0,
  size = 44,
  className = '',
  title = 'koko',
}: KokoEyesProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const stateRef = useRef({
    mood,
    gazeRef,
    gazeTarget,
    audioLevelRef,
    audioLevel,
    gx: 0,
    gy: 0,
    squashPos: 0,
    squashVel: 0,
    nextBounce: performance.now() + 2600,
    silentAmt: 0,
    mcpAmt: 0,
    dirty: true,
    lastGazeX: -9999,
    lastGazeY: -9999,
  });

  if (
    stateRef.current.mood !== mood ||
    stateRef.current.audioLevel !== audioLevel ||
    stateRef.current.gazeTarget !== gazeTarget
  ) {
    stateRef.current.dirty = true;
  }
  stateRef.current.mood = mood;
  stateRef.current.gazeRef = gazeRef;
  stateRef.current.gazeTarget = gazeTarget;
  stateRef.current.audioLevelRef = audioLevelRef;
  stateRef.current.audioLevel = audioLevel;

  // Trigger a tactile spring bounce whenever bounceSignal increments or mood changes
  useEffect(() => {
    stateRef.current.dirty = true;
    if (!window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      stateRef.current.squashVel += 5.4;
    }
  }, [bounceSignal, mood]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.round(size * dpr);
    canvas.height = Math.round(size * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    let raf = 0;
    let sleepTimer: number | null = null;
    let disposed = false;
    let last = performance.now();
    let cachedCx = 0;
    let cachedCy = 0;
    let lastRectRead = 0;

    const scheduleNext = (settled: boolean) => {
      if (disposed) return;
      if (settled) {
        sleepTimer = window.setTimeout(() => {
          sleepTimer = null;
          if (!disposed) raf = requestAnimationFrame(draw);
        }, 140);
      } else {
        raf = requestAnimationFrame(draw);
      }
    };

    const draw = (now: number) => {
      if (disposed) return;
      const dt = Math.min(64, now - last);
      last = now;
      const sec = dt / 1000;
      const st = stateRef.current;
      const liveAudio = st.audioLevelRef ? st.audioLevelRef.current : st.audioLevel;

      const activeGaze = st.gazeRef?.current ?? st.gazeTarget;
      const gazeChanged =
        activeGaze !== null &&
        (Math.abs(activeGaze.x - st.lastGazeX) > 1.5 || Math.abs(activeGaze.y - st.lastGazeY) > 1.5);

      if (gazeChanged && activeGaze) {
        st.lastGazeX = activeGaze.x;
        st.lastGazeY = activeGaze.y;
        st.dirty = true;
      }

      const isAnimatedMood =
        st.mood === 'scanning' ||
        st.mood === 'thinking' ||
        st.mood === 'mcp' ||
        st.mood === 'listening';

      if (!reduced.matches && now > st.nextBounce) {
        st.nextBounce = now + (st.mood === 'thinking' ? 950 : 3800 + Math.random() * 2800);
        st.squashVel += st.mood === 'thinking' ? 3.8 : 4.2;
        st.dirty = true;
      }

      let tx = 0;
      let ty = 0;
      if (activeGaze) {
        if (now - lastRectRead > 160 || lastRectRead === 0) {
          const rect = canvas.getBoundingClientRect();
          cachedCx = rect.left + rect.width * 0.5;
          cachedCy = rect.top + rect.height * 0.5;
          lastRectRead = now;
        }
        const dx = activeGaze.x - cachedCx;
        const dy = activeGaze.y - cachedCy;
        const d = Math.hypot(dx, dy) || 1;
        const mag = Math.min(1, d / 260);
        tx = (dx / d) * mag;
        ty = (dy / d) * mag;
      } else if (st.mood === 'scanning' || st.mood === 'thinking') {
        tx = Math.sin(now / 260) * 0.78;
        ty = -0.15 + Math.cos(now / 420) * 0.2;
      } else if (st.mood === 'mcp') {
        tx = Math.sin(now / 520) * 0.55;
        ty = Math.cos(now / 360) * 0.35;
      }

      const silentGoal = st.mood === 'silent' ? 1 : 0;
      const mcpGoal = st.mood === 'mcp' ? 1 : 0;

      const isSettled =
        !st.dirty &&
        !isAnimatedMood &&
        liveAudio < 0.01 &&
        Math.abs(tx - st.gx) < 0.004 &&
        Math.abs(ty - st.gy) < 0.004 &&
        Math.abs(st.squashPos) < 0.003 &&
        Math.abs(st.squashVel) < 0.02 &&
        Math.abs(silentGoal - st.silentAmt) < 0.005 &&
        Math.abs(mcpGoal - st.mcpAmt) < 0.005;

      if (isSettled) {
        scheduleNext(true);
        return;
      }

      st.dirty = false;

      const k = 1 - Math.exp(-dt / 90);
      st.gx += (tx - st.gx) * k;
      st.gy += (ty - st.gy) * k;

      st.silentAmt += (silentGoal - st.silentAmt) * (1 - Math.exp(-dt / 110));
      st.mcpAmt += (mcpGoal - st.mcpAmt) * (1 - Math.exp(-dt / 110));

      if (!reduced.matches) {
        st.squashVel += (-215 * st.squashPos - 12 * st.squashVel) * sec;
        st.squashPos += st.squashVel * sec;
        if (Math.abs(st.squashPos) < 0.002 && Math.abs(st.squashVel) < 0.015) {
          st.squashPos = 0;
          st.squashVel = 0;
        }
      } else {
        st.squashPos = 0;
        st.squashVel = 0;
      }

      ctx.clearRect(0, 0, size, size);
      const cx = size * 0.5;
      const cy = size * 0.5;
      const baseR = size * 0.45;
      const sq = clamp(st.squashPos - liveAudio * 0.15, -0.28, 0.36);
      const bodySy = clamp(1 - sq * 0.48, 0.78, 1.2);
      const bodySx = 1 / Math.sqrt(bodySy);

      // 1. Solid vermilion orb with MCP halo pulse
      if (st.mcpAmt > 0.05) {
        ctx.save();
        ctx.strokeStyle = `rgba(255, 77, 28, ${(0.35 + 0.25 * Math.sin(now / 180)) * st.mcpAmt})`;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(cx, cy, baseR * (1.1 + 0.06 * Math.sin(now / 180)), 0, Math.PI * 2);
        ctx.stroke();
        ctx.restore();
      }

      ctx.save();
      ctx.translate(cx, cy + sq * size * 0.05);
      ctx.scale(bodySx, bodySy);
      ctx.fillStyle = st.mood === 'alert' ? '#D92D20' : VERMILION;
      ctx.beginPath();
      ctx.arc(0, 0, baseR, 0, Math.PI * 2);
      ctx.fill();

      // 2. Twin bouncy optical aperture eyes
      const rr = baseR * 0.42;
      const sep = rr * 0.94 * (1 - sq * 0.12 + liveAudio * 0.08);
      const strokeW = Math.max(1.8, rr * 0.32);
      const eyeSy = clamp((1 - sq * 0.72) * (1 - st.silentAmt * 0.48), 0.36, 1.25);
      const eyeSx = 1 / Math.sqrt(Math.max(0.45, 1 - sq * 0.72));

      for (const side of [-1, 1]) {
        const ex = side * sep + st.gx * rr * 0.18;
        const ey = st.gy * rr * 0.16;
        const outerR = Math.max(2, rr * 0.72);
        const innerR = Math.max(1.2, outerR - strokeW * 0.5);

        ctx.save();
        ctx.translate(ex, ey);
        ctx.scale(eyeSx, eyeSy);

        ctx.strokeStyle = INK;
        ctx.lineWidth = strokeW;
        ctx.beginPath();
        ctx.arc(0, 0, outerR, 0, Math.PI * 2);
        ctx.stroke();

        // Subtle rotating reticle on larger sizes or thinking/mcp states
        if (size >= 38 && st.silentAmt < 0.7 && (st.mood === 'thinking' || st.mood === 'scanning' || st.mood === 'mcp')) {
          ctx.save();
          ctx.rotate(side * now * (st.mood === 'mcp' ? 0.004 : 0.003));
          ctx.strokeStyle = 'rgba(247, 243, 234, 0.7)';
          ctx.lineWidth = 1.2;
          ctx.setLineDash([innerR * 0.55, innerR * 0.4]);
          ctx.beginPath();
          ctx.arc(0, 0, innerR * 0.92, 0, Math.PI * 2);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.restore();
        }

        // Living parallax pupil + glint
        const px = st.gx * innerR * 0.42;
        const py = st.gy * innerR * 0.36;
        const pR = Math.max(1.4, innerR * lerp(0.44, 0.56, liveAudio + st.mcpAmt * 0.35));
        ctx.fillStyle = INK;
        ctx.beginPath();
        ctx.arc(px, py, pR, 0, Math.PI * 2);
        ctx.fill();

        if (pR >= 2.2) {
          ctx.fillStyle = st.mood === 'mcp' ? CREAM : VERMILION;
          ctx.beginPath();
          ctx.arc(px - pR * 0.28, py - pR * 0.28, Math.max(0.9, pR * 0.3), 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.restore();
      }

      ctx.restore();
      scheduleNext(false);
    };

    raf = requestAnimationFrame(draw);
    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      if (sleepTimer !== null) window.clearTimeout(sleepTimer);
    };
  }, [size]);

  return (
    <canvas
      ref={canvasRef}
      style={{ width: size, height: size, display: 'block', flexShrink: 0 }}
      className={className}
      role="img"
      aria-label={`${title} (${mood})`}
    />
  );
}
