import { useEffect, useRef, useState, type FormEvent, type MutableRefObject, type PointerEventHandler, type RefObject } from 'react';
import { KokoEyes } from './KokoEyes';
import type { EyeMood, TokenLedger } from '../lib/schema';
import type { DockedEdge, DockMode } from '../hooks/useKokoMotion';

interface FloatingCapsuleProps {
  uiMode: DockMode;
  dockRef: RefObject<HTMLDivElement | null>;
  dockedEdge: DockedEdge;
  peeking: boolean;
  mood: EyeMood;
  statusLine: string;
  livePhase: 'idle' | 'connecting' | 'listening' | 'speaking' | 'acting';
  liveTranscript: string;
  muted: boolean;
  allowAgentActions: boolean;
  usage: TokenLedger;
  dailyCapUsd: number;
  mcpActive: boolean;
  gazeRef: MutableRefObject<{ x: number; y: number } | null>;
  audioLevelRef: MutableRefObject<number>;
  bounceSignal: number;
  busy: boolean;
  hasDeck: boolean;
  bindDrag: (onTap?: () => void) => {
    onPointerDown: PointerEventHandler<HTMLElement>;
    onPointerMove: PointerEventHandler<HTMLElement>;
    onPointerUp: PointerEventHandler<HTMLElement>;
    onPointerCancel: PointerEventHandler<HTMLElement>;
  };
  onSetUiMode: (m: DockMode) => void;
  onSubmitPrompt: (text: string) => void;
  onStartLasso: () => void;
  onToggleLive: () => void;
  onToggleMute: () => void;
  onLookNow: () => void;
  onToggleActions: () => void;
  onOpenSettings: () => void;
  onClearDeck: () => void;
}

const WAVE_WEIGHTS = [0.45, 0.9, 1.0, 0.72, 0.42];

/**
 * Zero-lag morphing multi-mode floating Koko dock:
 *  - `orb`  (50x50px circle, default on Windows): drag to left/right edge to magnetically tuck into bezel,
 *           tap to expand, right-click Live, double-click Lasso.
 *  - `bar`  (42px slim icon-only pill): crisp input + compact icon buttons with hover tooltips.
 *  - `live` (42px obsidian Live Voice pill): real-time RMS waveform via direct DOM refs (0 React re-renders!).
 */
export function FloatingCapsule({
  uiMode,
  dockRef,
  dockedEdge,
  peeking,
  mood,
  statusLine,
  livePhase,
  liveTranscript,
  muted,
  allowAgentActions,
  usage,
  dailyCapUsd,
  mcpActive,
  gazeRef,
  audioLevelRef,
  bounceSignal,
  busy,
  hasDeck,
  bindDrag,
  onSetUiMode,
  onSubmitPrompt,
  onStartLasso,
  onToggleLive,
  onToggleMute,
  onLookNow,
  onToggleActions,
  onOpenSettings,
  onClearDeck,
}: FloatingCapsuleProps) {
  const [draft, setDraft] = useState('');
  const waveRef = useRef<HTMLDivElement | null>(null);

  // Direct DOM waveform animation at 20Hz ONLY while Live Voice pill is mounted (ZERO React re-renders!)
  useEffect(() => {
    if (uiMode !== 'live') return;
    const id = window.setInterval(() => {
      const container = waveRef.current;
      if (!container) return;
      const lvl = audioLevelRef.current;
      const bars = container.children;
      for (let i = 0; i < bars.length; i++) {
        const w = WAVE_WEIGHTS[i] ?? 0.6;
        const scale = Math.max(0.24, Math.min(1, 0.25 + lvl * w * 1.15));
        (bars[i] as HTMLElement).style.transform = `scaleY(${scale.toFixed(2)})`;
      }
    }, 50);
    return () => window.clearInterval(id);
  }, [uiMode, audioLevelRef]);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    const clean = draft.trim();
    if (!clean || busy) return;
    setDraft('');
    onSubmitPrompt(clean);
  };

  const orbDrag = bindDrag(() => onSetUiMode('bar'));
  const barDrag = bindDrag(() => onSetUiMode('orb'));
  const liveDrag = bindDrag(() => onSetUiMode('bar'));

  const phaseText =
    livePhase === 'connecting'
      ? 'Connecting…'
      : livePhase === 'speaking'
        ? 'Speaking'
        : livePhase === 'acting'
          ? 'Acting…'
          : muted
            ? 'Muted'
            : 'Listening';

  const isTucked = uiMode === 'orb' && dockedEdge !== null && !peeking;

  return (
    <div
      ref={dockRef}
      className={`koko-dock mode-${uiMode} ${mcpActive ? 'is-mcp' : ''} ${livePhase !== 'idle' ? 'is-live' : ''} ${isTucked ? `is-tucked is-tucked-${dockedEdge}` : ''}`}
      data-hit="true"
    >
      {uiMode === 'orb' && (
        <button
          type="button"
          className={`dock-orb ${isTucked ? 'is-tucked' : ''}`}
          aria-label="Open koko (drag to move or dock to screen edge, right-click for Live Voice, double-click to circle screen)"
          onContextMenu={(e) => {
            e.preventDefault();
            onToggleLive();
          }}
          onDoubleClick={onStartLasso}
          {...orbDrag}
        >
          <KokoEyes
            mood={mood}
            gazeRef={gazeRef}
            audioLevelRef={audioLevelRef}
            bounceSignal={bounceSignal}
            size={48}
          />
          {livePhase !== 'idle' && <span className="orb-live-dot" />}
          {mcpActive && <span className="orb-mcp-ring" />}
        </button>
      )}

      {uiMode === 'bar' && (
        <div className="dock-bar">
          <button
            type="button"
            className="dock-eye-handle"
            data-tip="Drag · Click to shrink"
            aria-label="Drag koko bar or click to collapse to orb"
            {...barDrag}
          >
            <KokoEyes
              mood={mood}
              gazeRef={gazeRef}
              audioLevelRef={audioLevelRef}
              bounceSignal={bounceSignal}
              size={32}
            />
          </button>

          <form className="dock-form" onSubmit={handleSubmit}>
            <input
              type="text"
              className="dock-input"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              placeholder={busy ? statusLine.slice(0, 28) || 'Working…' : 'Ask or command…'}
              title={statusLine}
              aria-label="Ask or command koko"
            />
          </form>

          <div className="dock-icons">
            <button
              type="button"
              className="di-btn is-accent"
              onClick={onStartLasso}
              data-tip="Circle (Ctrl+Shift+K)"
              aria-label="Circle screen region"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M2 5.5V2H5.5M10.5 2H14V5.5M14 10.5V14H10.5M5.5 14H2V10.5" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>

            <button
              type="button"
              className={`di-btn ${livePhase !== 'idle' ? 'is-live-on' : ''}`}
              onClick={onToggleLive}
              data-tip="Live Voice (Ctrl+Shift+L)"
              aria-label="Start Live Voice mode"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <rect x="5.5" y="1.7" width="5" height="8.2" rx="2.5" stroke="currentColor" strokeWidth="1.7" />
                <path d="M3 8.2a5 5 0 0 0 10 0M8 13.2v1.6" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
              </svg>
            </button>

            <button
              type="button"
              className={`di-btn ${allowAgentActions ? 'is-armed' : ''}`}
              onClick={onToggleActions}
              data-tip={allowAgentActions ? 'Screen Actions: ON' : 'Screen Actions: OFF'}
              aria-label="Toggle direct screen actions"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M3.2 2.2l9.6 4.6-4.2 1.3-1.4 4.3-4-10.2z" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
              </svg>
            </button>

            {hasDeck && (
              <button
                type="button"
                className="di-btn"
                onClick={onClearDeck}
                data-tip="Clear cards (Esc)"
                aria-label="Clear visual cards"
              >
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                  <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" />
                </svg>
              </button>
            )}

            <button
              type="button"
              className="di-btn"
              onClick={onOpenSettings}
              data-tip={`$${usage.today_usd.toFixed(4)} / $${dailyCapUsd.toFixed(2)}`}
              aria-label="Open Settings and Token Budget"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                <circle cx="5.5" cy="4.5" r="1.4" fill="var(--paper)" stroke="currentColor" strokeWidth="1.4" />
                <circle cx="10.5" cy="8" r="1.4" fill="var(--paper)" stroke="currentColor" strokeWidth="1.4" />
                <circle cx="6.8" cy="11.5" r="1.4" fill="var(--paper)" stroke="currentColor" strokeWidth="1.4" />
              </svg>
            </button>

            <button
              type="button"
              className="di-btn"
              onClick={() => onSetUiMode('orb')}
              data-tip="Collapse to orb"
              aria-label="Collapse to floating orb"
            >
              <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <circle cx="8" cy="8" r="4.2" stroke="currentColor" strokeWidth="1.7" />
              </svg>
            </button>
          </div>
        </div>
      )}

      {uiMode === 'live' && (
        <div className="dock-live">
          <button
            type="button"
            className="dock-eye-handle"
            data-tip="Drag · Click to open input"
            aria-label="Drag live pill"
            {...liveDrag}
          >
            <KokoEyes
              mood={mood}
              gazeRef={gazeRef}
              audioLevelRef={audioLevelRef}
              bounceSignal={bounceSignal}
              size={32}
            />
          </button>

          <div className="live-mid">
            <div className="live-wave" ref={waveRef} aria-hidden="true">
              {WAVE_WEIGHTS.map((_, i) => (
                <i key={i} style={{ transform: 'scaleY(0.25)' }} />
              ))}
            </div>
            <span className="live-label">{liveTranscript || phaseText}</span>
          </div>

          <div className="dock-icons">
            <button
              type="button"
              className={`di-btn is-dark-btn ${muted ? 'is-muted' : ''}`}
              onClick={onToggleMute}
              data-tip={muted ? 'Unmute mic' : 'Mute mic'}
              aria-label={muted ? 'Unmute microphone' : 'Mute microphone'}
            >
              {muted ? (
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                  <path d="M2.5 2.5l11 11M6 4.2a2.1 2.1 0 0 1 4.1.6v2.8M3.3 8.1a4.7 4.7 0 0 0 7.4 3.8M8 13v1.6" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                </svg>
              ) : (
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                  <rect x="5.6" y="1.8" width="4.8" height="7.8" rx="2.4" stroke="currentColor" strokeWidth="1.6" />
                  <path d="M3.2 8a4.8 4.8 0 0 0 9.6 0M8 12.8v1.6" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                </svg>
              )}
            </button>

            <button
              type="button"
              className="di-btn is-dark-btn"
              onClick={onLookNow}
              data-tip="Look at screen now"
              aria-label="Send fresh screen frame"
            >
              <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M1.6 8s2.4-4 6.4-4 6.4 4 6.4 4-2.4 4-6.4 4-6.4-4-6.4-4z" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
                <circle cx="8" cy="8" r="1.8" fill="currentColor" />
              </svg>
            </button>

            <button
              type="button"
              className="di-btn is-stop"
              onClick={onToggleLive}
              data-tip="End Live (Ctrl+Shift+L)"
              aria-label="Stop Live Voice"
            >
              <svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true">
                <rect x="1.5" y="1.5" width="9" height="9" rx="2" fill="currentColor" />
              </svg>
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
