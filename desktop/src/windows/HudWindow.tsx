import { useCallback, useEffect, useRef, useState, type MutableRefObject } from 'react';
import { KokoEyes } from '../components/KokoEyes';
import { BinaryLiveClient, FreeVoiceEngine, playWakeChime } from '../lib/liveAudio';
import { formatError, ipcInvoke, ipcListen, isTauri, startNativeDrag } from '../lib/ipc';
import { DEFAULT_SETTINGS, type AppSettings, type EyeMood, type VisualDeck } from '../lib/schema';

export interface HudWindowProps {
  previewCaption?: string;
  previewTopic?: string;
  previewMood?: EyeMood;
  previewSelection?: string | null;
  previewGazeRef?: MutableRefObject<{ x: number; y: number } | null>;
  onPreviewAction?: (action: 'live' | 'lasso' | 'settings' | 'close' | 'ask', value?: string) => void;
}

interface AskResponse {
  deck: VisualDeck;
  model_used: string;
  cached: boolean;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number;
}

const DEFAULT_CAPTION = 'Say "Hey koko", press Ctrl+Alt+K, or just type.';

const QUICK_PROMPTS = [
  { label: "What's on screen?", prompt: "What's on my screen right now? Summarize the key point clearly." },
  { label: 'Spot bugs', prompt: 'Spot any bugs, errors, or traps visible on my screen.' },
  { label: 'Summarize', prompt: 'Summarize what is currently on screen in 2 crisp bullets.' },
  { label: 'Check math', prompt: 'Verify the math, numbers, or costs visible on my screen.' },
  { label: 'Point it out', prompt: 'Annotate and point out the most important item on my screen.' },
] as const;

export function HudWindow({
  previewCaption,
  previewTopic,
  previewMood,
  previewSelection,
  previewGazeRef,
  onPreviewAction,
}: HudWindowProps) {
  const isPreview = !isTauri() || Boolean(onPreviewAction);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [hasKey, setHasKey] = useState(false);

  const [mood, setMood] = useState<EyeMood>(previewMood ?? 'idle');
  const [topic, setTopic] = useState(previewTopic ?? 'Ready');
  const [caption, setCaption] = useState(previewCaption ?? DEFAULT_CAPTION);
  const [isInterim, setIsInterim] = useState(false);
  const [liveActive, setLiveActive] = useState(false);
  const [muted, setMuted] = useState(false);
  const [typingMode, setTypingMode] = useState(false);
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [selectionText, setSelectionText] = useState<string | null>(previewSelection ?? null);
  const [bounce, setBounce] = useState(0);
  const [phase, setPhase] = useState<'enter' | 'open' | 'exit'>(isTauri() ? 'enter' : 'open');
  const woken = useRef(false);
  const exitTimer = useRef<number | null>(null);

  const liveClientRef = useRef<BinaryLiveClient | null>(null);
  const freeVoiceRef = useRef<FreeVoiceEngine | null>(null);
  const audioLevelRef = useRef(0);
  const localGazeRef = useRef<{ x: number; y: number } | null>(null);
  const activeGazeRef = previewGazeRef ?? localGazeRef;
  const waveBarsRef = useRef<(HTMLSpanElement | null)[]>([null, null, null, null]);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const settingsRef = useRef(settings);
  const hasKeyRef = useRef(hasKey);
  const liveActiveRef = useRef(liveActive);

  settingsRef.current = settings;
  hasKeyRef.current = hasKey;
  liveActiveRef.current = liveActive;

  useEffect(() => {
    if (previewMood) setMood(previewMood);
  }, [previewMood]);
  useEffect(() => {
    if (previewTopic !== undefined) setTopic(previewTopic);
  }, [previewTopic]);
  useEffect(() => {
    if (previewCaption !== undefined) {
      setCaption(previewCaption);
      setIsInterim(false);
    }
  }, [previewCaption]);
  useEffect(() => {
    if (previewSelection !== undefined) setSelectionText(previewSelection);
  }, [previewSelection]);

  // Ref-driven audio bar updater — ZERO React re-renders during speech!
  const updateAudioLevel = useCallback((lvl: number) => {
    audioLevelRef.current = lvl;
    const weights = [0.65, 1.0, 0.85, 0.55];
    for (let i = 0; i < 4; i++) {
      const el = waveBarsRef.current[i];
      if (!el) continue;
      const scale = Math.max(0.24, Math.min(1, 0.24 + lvl * weights[i] * 0.92));
      el.style.transform = `scaleY(${scale.toFixed(3)})`;
    }
  }, []);

  const animateOut = useCallback(() => {
    if (isPreview) return;
    setPhase('exit');
    if (exitTimer.current) window.clearTimeout(exitTimer.current);
    exitTimer.current = window.setTimeout(() => {
      void ipcInvoke('dismiss_hud').catch(() => {});
    }, 230);
  }, [isPreview]);

  const stopLive = useCallback(() => {
    liveClientRef.current?.stop();
    liveClientRef.current = null;
    freeVoiceRef.current?.stop();
    freeVoiceRef.current = null;
    setLiveActive(false);
    setMuted(false);
    setIsInterim(false);
    updateAudioLevel(0);
    setMood('idle');
    setTopic('Ready');
    setCaption(DEFAULT_CAPTION);
    if (!isPreview) {
      void ipcInvoke('live_stop').catch(() => {});
    }
  }, [isPreview, updateAudioLevel]);

  const toggleMute = useCallback(() => {
    setMuted((prev) => {
      const next = !prev;
      liveClientRef.current?.setMuted(next);
      freeVoiceRef.current?.setMuted(next);
      if (next) updateAudioLevel(0);
      return next;
    });
  }, [updateAudioLevel]);

  const askPrompt = useCallback(
    async (prompt: string, skipCapture = false, overrideLabel?: string) => {
      const trimmed = prompt.trim();
      if (!trimmed) return;
      setBounce((b) => b + 1);
      setSelectionText(null);
      setIsInterim(false);

      if (onPreviewAction) {
        onPreviewAction('ask', trimmed);
        return;
      }

      if (liveClientRef.current?.isActive) {
        setTopic('Live follow-up');
        setCaption(trimmed);
        liveClientRef.current.sendText(trimmed);
        return;
      }

      setBusy(true);
      setMood('thinking');
      setTopic(overrideLabel || 'Looking…');
      setCaption(trimmed);
      try {
        const resp = await ipcInvoke<AskResponse>('ask_koko', {
          req: {
            prompt: trimmed,
            skip_capture: skipCapture,
          },
        });
        setTopic(resp.deck.topic || 'Done');
        setCaption(resp.deck.say || 'Visual cards open beside your window.');
        setMood('happy');
      } catch (err) {
        const msg = formatError(err);
        if (msg.includes('NO_KEY')) {
          setTopic('Add a Gemini key');
          setCaption('Open settings to connect Gemini Live 1 or switch to Antigravity CLI.');
          setMood('alert');
        } else {
          setTopic('Something went wrong');
          setCaption(msg.slice(0, 140));
          setMood('alert');
        }
      } finally {
        setBusy(false);
      }
    },
    [onPreviewAction]
  );

  const startLive = useCallback(
    async (initialPrompt?: string) => {
      if (onPreviewAction) {
        onPreviewAction('live', initialPrompt);
        setLiveActive((v) => !v);
        setMuted(false);
        return;
      }

      stopLive();
      setBounce((b) => b + 1);
      setTypingMode(false);
      setSelectionText(null);
      setMuted(false);
      setIsInterim(false);

      const useFreeAgy =
        settingsRef.current.ai_backend === 'antigravity' ||
        (settingsRef.current.ai_backend === 'auto' && !hasKeyRef.current);

      if (useFreeAgy) {
        const free = new FreeVoiceEngine();
        freeVoiceRef.current = free;
        const ok = free.start(
          (interim) => {
            setMood('listening');
            setTopic('Listening…');
            setCaption(interim);
            setIsInterim(true);
          },
          (finalText) => {
            setIsInterim(false);
            setCaption(finalText);
            void askPrompt(finalText, false, 'Thinking…');
          },
          updateAudioLevel,
          (msg) => {
            setIsInterim(false);
            setTopic('Voice unavailable');
            setCaption(msg);
            setMood('alert');
          },
          () => setMood('listening')
        );
        if (ok) {
          setLiveActive(true);
          setMood('listening');
          setTopic('Listening (Antigravity)');
          setCaption('Speak naturally — pause to run automatically.');
          if (initialPrompt) void askPrompt(initialPrompt);
        }
        return;
      }

      try {
        setLiveActive(true);
        setMood('thinking');
        setTopic('Connecting…');
        setCaption('Opening binary Live 1 stream…');
        const wsUrl = await ipcInvoke<string>('get_live_ws_url');
        const client = new BinaryLiveClient();
        liveClientRef.current = client;

        await client.start(
          wsUrl,
          {
            onState: (state, detail) => {
              if (state === 'ready' || state === 'connected' || state === 'listening') {
                setMood('listening');
                setTopic('Listening');
                setIsInterim(false);
                setCaption(detail || 'Speak or press the square icon to circle your screen.');
              } else if (state === 'thinking') {
                setMood('thinking');
                setTopic('Thinking…');
              } else if (state === 'speaking') {
                setMood('happy');
                setTopic('Explaining');
                setIsInterim(false);
              } else if (state === 'acting') {
                setMood('mcp');
                setTopic('Acting');
                setIsInterim(false);
                if (detail) setCaption(detail);
              } else if (state === 'idle' || state === 'sleeping' || state === 'closed') {
                setLiveActive(false);
                setMuted(false);
                setIsInterim(false);
                updateAudioLevel(0);
                setMood('silent');
                setTopic('Standing by');
                setCaption(detail || 'Paused. Say "Hey koko" or tap the mic.');
                if (woken.current) {
                  woken.current = false;
                  window.setTimeout(() => {
                    if (!liveActiveRef.current) animateOut();
                  }, 2200);
                }
              }
            },
            onTranscript: (role, text, interim) => {
              if (role === 'user') {
                setTopic(interim ? 'Hearing…' : 'You');
                setCaption(text);
                setIsInterim(Boolean(interim));
              } else {
                setTopic('Explaining');
                setCaption(text);
                setIsInterim(false);
                setMood('happy');
              }
            },
            onInterrupted: () => {
              setMood('listening');
              setTopic('Listening');
              setIsInterim(false);
            },
            onError: (msg) => {
              setMood('alert');
              setTopic('Live error');
              setIsInterim(false);
              setCaption(msg.slice(0, 140));
            },
            onMicLevel: updateAudioLevel,
            onSpeakerLevel: updateAudioLevel,
          },
          initialPrompt
        );
      } catch (err) {
        liveClientRef.current = null;
        setLiveActive(false);
        setMuted(false);
        setIsInterim(false);
        updateAudioLevel(0);
        setMood('alert');
        setTopic('Live could not start');
        setCaption(formatError(err).slice(0, 140));
      }
    },
    [animateOut, askPrompt, onPreviewAction, stopLive, updateAudioLevel]
  );

  const toggleLive = useCallback(() => {
    if (liveActiveRef.current) stopLive();
    else void startLive();
  }, [startLive, stopLive]);

  // Load settings, key status & subscribe to native Tauri events
  useEffect(() => {
    if (isPreview) return;
    let alive = true;

    const refreshStatus = async () => {
      try {
        const [s, hk] = await Promise.all([
          ipcInvoke<AppSettings>('get_settings'),
          ipcInvoke<boolean>('has_api_key'),
        ]);
        if (!alive) return;
        setSettings({ ...DEFAULT_SETTINGS, ...s });
        setHasKey(hk);
      } catch {
        // ignore
      }
    };
    void refreshStatus();

    const unlisteners: (() => void)[] = [];

    void ipcListen<{ x: number; y: number }>('koko://cursor-gaze', (pt) => {
      if (alive) localGazeRef.current = pt;
    }).then((u) => unlisteners.push(u));

    void ipcListen<AppSettings>('koko://settings', (next) => {
      if (!alive) return;
      setSettings((prev) => ({ ...prev, ...next }));
      void ipcInvoke<boolean>('has_api_key').then((hk) => {
        if (alive) setHasKey(hk);
      });
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ action?: string; prompt?: string }>('koko://hud-cmd', (payload) => {
      if (!alive) return;
      if (payload.action === 'toggle_live') {
        toggleLive();
      } else if (payload.action === 'wake') {
        if (!liveActiveRef.current) {
          woken.current = true;
          playWakeChime();
          void startLive();
        }
      } else if (payload.action === 'start_live') {
        void startLive(payload.prompt);
      } else if (payload.action === 'stop_live') {
        stopLive();
      } else if (payload.action === 'dismiss') {
        stopLive();
        animateOut();
      } else if (payload.action === 'ask' && payload.prompt) {
        void askPrompt(payload.prompt);
      }
    }).then((u) => unlisteners.push(u));

    void ipcListen('koko://hud-shown', () => {
      if (!alive) return;
      if (exitTimer.current) window.clearTimeout(exitTimer.current);
      setPhase('enter');
      setBounce((b) => b + 1);
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ text?: string }>('koko://selection-quick', (payload) => {
      if (!alive) return;
      const text = (payload.text || '').trim();
      if (text) {
        setSelectionText(text);
        setTypingMode(false);
        setIsInterim(false);
        setTopic('Selected text');
        setCaption(text.slice(0, 120));
        setMood('scanning');
        setBounce((b) => b + 1);
      }
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ rect?: unknown }>('koko://lasso-captured', () => {
      if (!alive) return;
      setMood('scanning');
      setIsInterim(false);
      setTopic('Screen highlighted');
      setCaption('Ask anything about that region…');
      setTypingMode(true);
      setBounce((b) => b + 1);
      window.setTimeout(() => inputRef.current?.focus(), 40);
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ label?: string }>('koko://action', (payload) => {
      if (!alive) return;
      if (payload.label) {
        setMood('mcp');
        setIsInterim(false);
        setTopic('Acting');
        setCaption(payload.label);
      }
    }).then((u) => unlisteners.push(u));

    return () => {
      alive = false;
      unlisteners.forEach((fn) => fn());
      liveClientRef.current?.stop();
      freeVoiceRef.current?.stop();
    };
  }, [animateOut, askPrompt, isPreview, startLive, stopLive, toggleLive]);

  const handleOpenLasso = () => {
    setBounce((b) => b + 1);
    if (onPreviewAction) {
      onPreviewAction('lasso');
      return;
    }
    void ipcInvoke('begin_lasso');
  };

  const handleOpenSettings = () => {
    if (onPreviewAction) {
      onPreviewAction('settings');
      return;
    }
    void ipcInvoke('open_settings_window');
  };

  const handleDismiss = () => {
    stopLive();
    if (onPreviewAction) {
      onPreviewAction('close');
      return;
    }
    animateOut();
  };

  const handleSelectionChip = (kind: 'explain' | 'summarize' | 'fix' | 'translate') => {
    if (!selectionText) return;
    const prompts = {
      explain: `Explain this clearly in plain words:\n\n${selectionText}`,
      summarize: `Summarize this in 2 crisp bullets:\n\n${selectionText}`,
      fix: `Spot any error, trap, or improvement in this:\n\n${selectionText}`,
      translate: `Translate this clearly to simple English:\n\n${selectionText}`,
    };
    void askPrompt(prompts[kind], true, kind[0].toUpperCase() + kind.slice(1));
  };

  const eyebrowState = liveActive
    ? muted
      ? 'MUTED'
      : 'LISTENING'
    : busy
      ? 'THINKING'
      : mood === 'mcp'
        ? 'ACTING'
        : mood === 'happy'
          ? 'ANSWERING'
          : mood === 'alert'
            ? 'HICCUP'
            : 'READY';

  return (
    <div className="hud-root" data-phase={phase} onAnimationEnd={() => phase === 'enter' && setPhase('open')}>
      {selectionText && (
        <div className="hud-quick-strip">
          <span className="hud-quick-label">0-img</span>
          <button type="button" onClick={() => handleSelectionChip('explain')}>Explain</button>
          <button type="button" onClick={() => handleSelectionChip('summarize')}>Summarize</button>
          <button type="button" onClick={() => handleSelectionChip('fix')}>Fix</button>
          <button type="button" onClick={() => handleSelectionChip('translate')}>Translate</button>
          <button
            type="button"
            className="hud-quick-x"
            aria-label="Dismiss selection"
            onClick={() => setSelectionText(null)}
          >
            ×
          </button>
        </div>
      )}

      {!selectionText && typingMode && !draft.trim() && (
        <div className="hud-prompts-strip" aria-label="Quick actions">
          {QUICK_PROMPTS.map((item) => (
            <button
              key={item.label}
              type="button"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                setTypingMode(false);
                setDraft('');
                void askPrompt(item.prompt, false, item.label);
              }}
            >
              {item.label}
            </button>
          ))}
        </div>
      )}

      <div className={`hud-shell ${liveActive ? 'is-live' : ''}`}>
        <div
          className="hud-avatar-drag"
          title="Drag koko"
          onPointerDown={(e) => {
            if (e.button === 0 && !isPreview) startNativeDrag();
          }}
        >
          <KokoEyes
            mood={mood}
            gazeRef={activeGazeRef}
            audioLevelRef={audioLevelRef}
            bounceSignal={bounce}
            size={46}
          />
        </div>

        <div
          className="hud-copy"
          onClick={() => {
            if (!typingMode) {
              setTypingMode(true);
              window.setTimeout(() => inputRef.current?.focus(), 20);
            }
          }}
        >
          <div className="hud-eyebrow">
            <span className={`hud-dot ${liveActive ? (muted ? 'is-muted' : 'is-live') : busy ? 'is-busy' : ''}`} />
            <span>KOKO · {eyebrowState}</span>
          </div>

          {typingMode ? (
            <form
              className="hud-input-form"
              onSubmit={(e) => {
                e.preventDefault();
                const q = draft.trim();
                if (!q) {
                  setTypingMode(false);
                  return;
                }
                setDraft('');
                setTypingMode(false);
                void askPrompt(q);
              }}
            >
              <input
                ref={inputRef}
                type="text"
                className="hud-input"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Escape') {
                    setDraft('');
                    setTypingMode(false);
                  }
                }}
                onBlur={() => {
                  if (!draft.trim()) setTypingMode(false);
                }}
                placeholder="Ask about your screen…"
                aria-label="Ask koko"
              />
            </form>
          ) : (
            <>
              <div className="hud-topic">{topic}</div>
              <div className={`hud-caption ${isInterim ? 'is-interim' : ''}`}>{caption}</div>
            </>
          )}
        </div>

        <div className="hud-actions">
          {liveActive && (
            <button
              type="button"
              className={`hud-icon-btn ${muted ? 'is-muted' : ''}`}
              onClick={toggleMute}
              title={muted ? 'Unmute microphone' : 'Mute microphone'}
              aria-label={muted ? 'Unmute microphone' : 'Mute microphone'}
              aria-pressed={muted}
            >
              {muted ? (
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M9 9v3a3 3 0 0 0 5.12 2.12M15 9.34V5a3 3 0 0 0-5.94-.6" />
                  <path d="M17 16.95A7 7 0 0 1 5 12v-2m14 0v2a7 7 0 0 1-.11 1.23" />
                  <path d="M12 19v3M8 22h8M2 2l20 20" />
                </svg>
              ) : (
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <rect x="9" y="2" width="6" height="11" rx="3" />
                  <path d="M5 10v2a7 7 0 0 0 14 0v-2M12 19v3M8 22h8" />
                </svg>
              )}
            </button>
          )}

          <button
            type="button"
            className={`hud-icon-btn ${liveActive ? 'is-active' : ''}`}
            onClick={toggleLive}
            title={liveActive ? 'Stop Live voice (Ctrl+Alt+K)' : 'Talk to koko (Ctrl+Alt+K)'}
            aria-label={liveActive ? 'Stop voice' : 'Start voice'}
          >
            <span className="hud-wave" aria-hidden="true">
              {[0, 1, 2, 3].map((i) => (
                <span
                  key={i}
                  ref={(el) => {
                    waveBarsRef.current[i] = el;
                  }}
                />
              ))}
            </span>
          </button>

          <button
            type="button"
            className="hud-icon-btn"
            onClick={handleOpenLasso}
            title="Circle part of screen (Ctrl+Shift+K)"
            aria-label="Highlight screen"
          >
            <svg width="16" height="16" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
              <path d="M6 2.5H3.5a1 1 0 0 0-1 1V6M12 2.5h2.5a1 1 0 0 1 1 1V6M15.5 12v2.5a1 1 0 0 1-1 1H12M6 15.5H3.5a1 1 0 0 1-1-1V12" />
              <circle cx="9" cy="9" r="2.2" />
            </svg>
          </button>

          <button
            type="button"
            className="hud-icon-btn"
            onClick={handleOpenSettings}
            title="Settings"
            aria-label="Open settings"
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </button>

          <button
            type="button"
            className="hud-icon-btn"
            onClick={handleDismiss}
            title="Hide HUD (tray stays active)"
            aria-label="Hide HUD"
          >
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  );
}
