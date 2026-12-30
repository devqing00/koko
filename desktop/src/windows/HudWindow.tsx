import { useCallback, useEffect, useRef, useState, type MutableRefObject, type ReactNode } from 'react';
import { KokoEyes } from '../components/KokoEyes';
import { BinaryLiveClient, FreeVoiceEngine, playWakeChime } from '../lib/liveAudio';
import { formatError, ipcInvoke, ipcListen, isTauri, startNativeDrag } from '../lib/ipc';
import { DEFAULT_SETTINGS, type AppSettings, type EyeMood, type VisualDeck } from '../lib/schema';

export type HudMode = 'collapsed' | 'compact' | 'expanded';

export interface HudMessage {
  id: string;
  role: 'user' | 'koko';
  text: string;
  ts: number;
  interrupted?: boolean;
}

export interface HudWindowProps {
  previewCaption?: string;
  previewTopic?: string;
  previewMood?: EyeMood;
  previewSelection?: string | null;
  previewMode?: HudMode;
  previewMessages?: HudMessage[];
  previewDeckCount?: number;
  previewGazeRef?: MutableRefObject<{ x: number; y: number } | null>;
  onPreviewModeChange?: (mode: HudMode) => void;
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

interface DeckMeta {
  count: number;
  topic: string;
  visible: boolean;
}

const DEFAULT_CAPTION = 'Say "Hey koko" or "koko", press Ctrl+Alt+K, or just type.';

const QUICK_PROMPTS = [
  { label: "What's on screen?", prompt: "What's on my screen right now? Summarize the key point clearly." },
  { label: 'Spot bugs', prompt: 'Spot any bugs, errors, or traps visible on my screen.' },
  { label: 'Summarize', prompt: 'Summarize what is currently on screen in 2 crisp bullets.' },
  { label: 'Check math', prompt: 'Verify the math, numbers, or costs visible on my screen.' },
  { label: 'Point it out', prompt: 'Annotate and point out the most important item on my screen.' },
] as const;

const MODE_RANK: Record<HudMode, number> = {
  collapsed: 0,
  compact: 1,
  expanded: 2,
};

function needsAutoExpand(text: string): boolean {
  return text.length > 135 || text.includes('\n');
}

function renderCodeSpans(text: string, keyPrefix: string): ReactNode[] {
  return text.split(/(`[^`]+`)/g).map((seg, i) => {
    if (seg.startsWith('`') && seg.endsWith('`') && seg.length > 2) {
      return <code key={`${keyPrefix}-c-${i}`} className="hud-inline-code">{seg.slice(1, -1)}</code>;
    }
    return seg;
  });
}

function renderInlineFormatted(text: string): ReactNode[] {
  return text.split(/(\*\*[^*]+\*\*)/g).map((tok, i) => {
    if (tok.startsWith('**') && tok.endsWith('**') && tok.length > 4) {
      return <strong key={`b-${i}`}>{renderCodeSpans(tok.slice(2, -2), `b-${i}`)}</strong>;
    }
    return <span key={`t-${i}`}>{renderCodeSpans(tok, `t-${i}`)}</span>;
  });
}

/** Pure-React safe Markdown-lite renderer (bold, inline code, bullets, numbered lists, paragraphs). */
function renderFormattedBlocks(text: string): ReactNode {
  const lines = text.split('\n');
  const blocks: ReactNode[] = [];
  let listItems: { ordered: boolean; text: string }[] = [];

  const flushList = (keyBase: number) => {
    if (listItems.length === 0) return;
    const isOrdered = listItems[0].ordered;
    const items = listItems.map((it, idx) => <li key={idx}>{renderInlineFormatted(it.text)}</li>);
    blocks.push(
      isOrdered ? (
        <ol key={`ol-${keyBase}`} className="hud-md-list">{items}</ol>
      ) : (
        <ul key={`ul-${keyBase}`} className="hud-md-list">{items}</ul>
      )
    );
    listItems = [];
  };

  lines.forEach((raw, idx) => {
    const line = raw.trim();
    if (!line) {
      flushList(idx);
      return;
    }
    const bullet = line.match(/^[•\-*]\s+(.*)$/);
    const numbered = line.match(/^\d+\.\s+(.*)$/);
    if (bullet) {
      if (listItems.length > 0 && listItems[0].ordered) flushList(idx);
      listItems.push({ ordered: false, text: bullet[1] });
    } else if (numbered) {
      if (listItems.length > 0 && !listItems[0].ordered) flushList(idx);
      listItems.push({ ordered: true, text: numbered[1] });
    } else {
      flushList(idx);
      blocks.push(<p key={`p-${idx}`} className="hud-md-p">{renderInlineFormatted(line)}</p>);
    }
  });
  flushList(lines.length);
  return blocks;
}

export function HudWindow({
  previewCaption,
  previewTopic,
  previewMood,
  previewSelection,
  previewMode,
  previewMessages,
  previewDeckCount,
  previewGazeRef,
  onPreviewModeChange,
  onPreviewAction,
}: HudWindowProps) {
  const isPreview = !isTauri() || Boolean(onPreviewAction);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [hasKey, setHasKey] = useState(false);

  const [hudMode, setHudMode] = useState<HudMode>(previewMode ?? 'compact');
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
  const [messages, setMessages] = useState<HudMessage[]>(previewMessages ?? []);
  const [deckMeta, setDeckMeta] = useState<DeckMeta>({
    count: previewDeckCount ?? 0,
    topic: previewTopic ?? '',
    visible: (previewDeckCount ?? 0) > 0,
  });
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [expandedHeight, setExpandedHeight] = useState<number | null>(null);
  const [bounce, setBounce] = useState(0);
  const [stealth, setStealth] = useState(false);
  const [phase, setPhase] = useState<'enter' | 'open' | 'exit'>(isTauri() ? 'enter' : 'open');

  const woken = useRef(false);
  const exitTimer = useRef<number | null>(null);
  const shrinkTimer = useRef<number | null>(null);
  const userPinnedCollapsedRef = useRef(false);
  const hudModeRef = useRef<HudMode>(hudMode);
  const askGenRef = useRef(0);
  const readerRef = useRef<HTMLDivElement | null>(null);
  const expandedColRef = useRef<HTMLDivElement | null>(null);
  const shellRef = useRef<HTMLDivElement | null>(null);
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const lastSentHeightRef = useRef<number>(0);
  const userScrolledUpRef = useRef(false);

  const liveClientRef = useRef<BinaryLiveClient | null>(null);
  const freeVoiceRef = useRef<FreeVoiceEngine | null>(null);
  const audioLevelRef = useRef(0);
  const localGazeRef = useRef<{ x: number; y: number } | null>(null);
  const activeGazeRef = previewGazeRef ?? localGazeRef;
  const waveBarsRef = useRef<(HTMLSpanElement | null)[]>([null, null, null, null]);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const composerRef = useRef<HTMLInputElement | null>(null);
  const settingsRef = useRef(settings);
  const hasKeyRef = useRef(hasKey);
  const liveActiveRef = useRef(liveActive);

  settingsRef.current = settings;
  hasKeyRef.current = hasKey;
  liveActiveRef.current = liveActive;
  hudModeRef.current = hudMode;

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
  useEffect(() => {
    if (previewMode) setHudMode(previewMode);
  }, [previewMode]);
  useEffect(() => {
    if (previewMessages) setMessages(previewMessages);
  }, [previewMessages]);
  useEffect(() => {
    if (previewDeckCount !== undefined) {
      setDeckMeta((prev) => ({ ...prev, count: previewDeckCount, visible: previewDeckCount > 0 }));
    }
  }, [previewDeckCount]);

  // Close `⋯` micro-drawer on outside pointer click or Escape key
  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (drawerRef.current?.contains(target)) return;
      if ((target as HTMLElement).closest?.('.hud-more-btn')) return;
      setMenuOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMenuOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [menuOpen]);

  // Adaptive height for expanded Editorial Sheet (clamped 220..460px)
  useEffect(() => {
    if (hudMode !== 'expanded') {
      lastSentHeightRef.current = 0;
      return;
    }
    const measure = () => {
      const readerEl = readerRef.current;
      const headH = 56;
      const composerH = 54;
      const raw = headH + composerH + (readerEl ? readerEl.scrollHeight : 140) + 12;
      const clamped = Math.max(220, Math.min(460, Math.round(raw)));
      setExpandedHeight(clamped);
      if (!isPreview && Math.abs(clamped - lastSentHeightRef.current) >= 12) {
        lastSentHeightRef.current = clamped;
        void ipcInvoke('set_hud_mode', { mode: 'expanded', height: clamped }).catch(() => {});
      }
    };
    measure();
    if (typeof ResizeObserver === 'undefined' || !readerRef.current) return;
    const ro = new ResizeObserver(measure);
    ro.observe(readerRef.current);
    return () => ro.disconnect();
  }, [hudMode, messages, isInterim, isPreview]);

  // Keep native compact window tight (100px) so transparent room never steals clicks from bottom inputs (e.g., WhatsApp)
  useEffect(() => {
    if (isPreview || hudMode !== 'compact') return;
    const wantCompactH =
      menuOpen || Boolean(selectionText) || (typingMode && !draft.trim()) ? 164 : 100;
    void ipcInvoke('set_hud_mode', { mode: 'compact', height: wantCompactH }).catch(() => {});
  }, [isPreview, hudMode, menuOpen, selectionText, typingMode, draft]);

  // Smart auto-scroll for expanded full-response reader (pauses when user scrolls upward)
  useEffect(() => {
    if (hudMode !== 'expanded' || !readerRef.current || userScrolledUpRef.current) return;
    readerRef.current.scrollTop = readerRef.current.scrollHeight;
  }, [messages, hudMode]);

  // Coordinated zero-clip native window + CSS spring morph
  const transitionHudMode = useCallback(
    (next: HudMode, userInitiated = false) => {
      setMenuOpen(false);
      if (shrinkTimer.current) {
        window.clearTimeout(shrinkTimer.current);
        shrinkTimer.current = null;
      }
      if (userInitiated) {
        userPinnedCollapsedRef.current = next === 'collapsed';
      }
      const prev = hudModeRef.current;
      onPreviewModeChange?.(next);
      if (isPreview) {
        setHudMode(next);
        if (next === 'expanded') userScrolledUpRef.current = false;
        return;
      }
      if (MODE_RANK[next] > MODE_RANK[prev]) {
        // Grow native window FIRST so CSS spring expands into ready transparent room
        void ipcInvoke('set_hud_mode', { mode: next }).catch(() => {});
        requestAnimationFrame(() => {
          setHudMode(next);
          if (next === 'expanded') userScrolledUpRef.current = false;
        });
      } else if (MODE_RANK[next] < MODE_RANK[prev]) {
        // Shrink CSS FIRST, then trim native window after spring completes
        setHudMode(next);
        shrinkTimer.current = window.setTimeout(() => {
          void ipcInvoke('set_hud_mode', { mode: next }).catch(() => {});
          shrinkTimer.current = null;
        }, 240);
      } else {
        setHudMode(next);
      }
    },
    [isPreview, onPreviewModeChange]
  );

  const upsertTurnMessage = useCallback(
    (id: string, role: 'user' | 'koko', text: string, interrupted?: boolean) => {
      const cleaned = text.trim();
      if (!cleaned) return;
      setMessages((prev) => {
        const idx = prev.findIndex((m) => m.id === id);
        if (idx >= 0) {
          const updated = [...prev];
          updated[idx] = {
            ...updated[idx],
            text: cleaned,
            interrupted: interrupted ?? updated[idx].interrupted,
          };
          return updated;
        }
        const next = [...prev, { id, role, text: cleaned, ts: Date.now(), interrupted }];
        return next.length > 40 ? next.slice(next.length - 40) : next;
      });
    },
    []
  );

  const maybeAutoExpand = useCallback(
    (text: string) => {
      if (
        needsAutoExpand(text) &&
        hudModeRef.current === 'compact' &&
        !userPinnedCollapsedRef.current
      ) {
        transitionHudMode('expanded', false);
      }
    },
    [transitionHudMode]
  );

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
      userPinnedCollapsedRef.current = false;
      if (hudModeRef.current === 'collapsed') {
        transitionHudMode('compact', false);
      }
      setBounce((b) => b + 1);
      setSelectionText(null);
      setIsInterim(false);
      userScrolledUpRef.current = false;

      if (onPreviewAction) {
        upsertTurnMessage(`u-${Date.now()}`, 'user', trimmed);
        onPreviewAction('ask', trimmed);
        return;
      }

      if (liveClientRef.current?.isActive) {
        upsertTurnMessage(`u-${Date.now()}`, 'user', trimmed);
        setTopic('Live follow-up');
        setCaption(trimmed);
        liveClientRef.current.sendText(trimmed);
        return;
      }

      // Supersede any slower in-flight ask_koko request so new prompts always win
      const gen = ++askGenRef.current;
      upsertTurnMessage(`u-${gen}`, 'user', trimmed);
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
        if (gen !== askGenRef.current) return;
        const answer = resp.deck.say || 'Visual cards open beside your window.';
        setTopic(resp.deck.topic || 'Done');
        setCaption(answer);
        setMood('happy');
        upsertTurnMessage(`k-${gen}`, 'koko', answer);
        maybeAutoExpand(answer);
      } catch (err) {
        if (gen !== askGenRef.current) return;
        const msg = formatError(err);
        if (msg.includes('NO_KEY')) {
          const hint = 'Open settings to connect Gemini Live 1 or switch to Antigravity CLI.';
          setTopic('Add a Gemini key');
          setCaption(hint);
          setMood('alert');
          upsertTurnMessage(`k-${gen}`, 'koko', hint);
        } else {
          setTopic('Something went wrong');
          setCaption(msg.slice(0, 140));
          setMood('alert');
          upsertTurnMessage(`k-${gen}`, 'koko', msg);
        }
      } finally {
        if (gen === askGenRef.current) setBusy(false);
      }
    },
    [maybeAutoExpand, onPreviewAction, transitionHudMode, upsertTurnMessage]
  );

  const startLive = useCallback(
    async (initialPrompt?: string) => {
      userPinnedCollapsedRef.current = false;
      if (hudModeRef.current === 'collapsed') {
        transitionHudMode('compact', false);
      }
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
                if (detail) setCaption(detail);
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
                setCaption(detail || 'Standing by · tap wave or say "Hey koko".');
                woken.current = false;
              }
            },
            onTranscript: (role, text, opts) => {
              const full = (opts?.full || text || '').trim();
              if (!full) return;
              const interim = Boolean(opts?.interim);
              const tid = opts?.turnId ?? 0;
              if (role === 'user') {
                setTopic(interim ? 'Hearing…' : 'You');
                setCaption(full);
                setIsInterim(interim);
                if (!interim) {
                  upsertTurnMessage(`live-u-${tid}`, 'user', full);
                }
              } else {
                setTopic('Explaining');
                setCaption(full);
                setIsInterim(false);
                setMood('happy');
                upsertTurnMessage(`live-k-${tid}`, 'koko', full);
                maybeAutoExpand(full);
              }
            },
            onInterrupted: (turnId) => {
              setMood('listening');
              setTopic('Listening');
              setIsInterim(false);
              if (turnId !== undefined) {
                setMessages((prev) =>
                  prev.map((m) =>
                    m.id === `live-k-${turnId}` ? { ...m, interrupted: true } : m
                  )
                );
              }
            },
            onTurnComplete: () => {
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
    [animateOut, askPrompt, maybeAutoExpand, onPreviewAction, stopLive, transitionHudMode, updateAudioLevel, upsertTurnMessage]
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

    void ipcListen<DeckMeta>('koko://deck-meta', (meta) => {
      if (!alive) return;
      setDeckMeta({
        count: Number(meta.count ?? 0),
        topic: String(meta.topic ?? ''),
        visible: Boolean(meta.visible),
      });
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ action?: string; prompt?: string }>('koko://hud-cmd', (payload) => {
      if (!alive) return;
      if (payload.action === 'toggle_live') {
        toggleLive();
      } else if (payload.action === 'wake') {
        userPinnedCollapsedRef.current = false;
        if (hudModeRef.current === 'collapsed') transitionHudMode('compact', false);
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
      userPinnedCollapsedRef.current = false;
      setHudMode('compact');
      setPhase('enter');
      setBounce((b) => b + 1);
    }).then((u) => unlisteners.push(u));

    void ipcListen<{ text?: string }>('koko://selection-quick', (payload) => {
      if (!alive) return;
      const text = (payload.text || '').trim();
      if (text) {
        userPinnedCollapsedRef.current = false;
        if (hudModeRef.current === 'collapsed') transitionHudMode('compact', false);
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
      userPinnedCollapsedRef.current = false;
      if (hudModeRef.current === 'collapsed') transitionHudMode('compact', false);
      setMood('scanning');
      setIsInterim(false);
      setTopic('Screen highlighted');
      setCaption('Ask anything about that region…');
      setTypingMode(true);
      setBounce((b) => b + 1);
      window.setTimeout(() => {
        if (hudModeRef.current === 'expanded') composerRef.current?.focus();
        else inputRef.current?.focus();
      }, 40);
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

    void ipcListen<{ active?: boolean; mode?: HudMode }>('koko://stealth', (payload) => {
      if (!alive) return;
      const on = Boolean(payload.active);
      setStealth(on);
      if (on) {
        setMenuOpen(false);
      } else if (payload.mode) {
        hudModeRef.current = payload.mode;
        setHudMode(payload.mode);
      }
    }).then((u) => unlisteners.push(u));

    return () => {
      alive = false;
      unlisteners.forEach((fn) => fn());
      if (shrinkTimer.current) window.clearTimeout(shrinkTimer.current);
      if (exitTimer.current) window.clearTimeout(exitTimer.current);
      liveClientRef.current?.stop();
      freeVoiceRef.current?.stop();
    };
  }, [animateOut, askPrompt, isPreview, startLive, stopLive, toggleLive, transitionHudMode]);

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

  const handleToggleCards = () => {
    const next = !deckMeta.visible;
    setDeckMeta((prev) => ({ ...prev, visible: next }));
    if (!isPreview) {
      void ipcInvoke('toggle_cards_visibility', { show: next }).catch(() => {});
    }
  };

  const handleCopyText = (id: string, text: string) => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedId(id);
      window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1400);
    });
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

  const latestKokoMsg = [...messages].reverse().find((m) => m.role === 'koko');
  const displayCaption = caption || latestKokoMsg?.text || DEFAULT_CAPTION;
  const canReadMore = displayCaption.length > 105 || displayCaption.includes('\n') || messages.length > 0;
  const orbLabel = liveActive
    ? muted
      ? 'Muted'
      : mood === 'happy'
        ? 'Speaking'
        : 'Listening'
    : busy
      ? 'Thinking'
      : 'koko';

  const submitDraft = (fromExpanded: boolean) => {
    const q = draft.trim();
    if (!q) {
      if (!fromExpanded) setTypingMode(false);
      return;
    }
    setDraft('');
    if (!fromExpanded) setTypingMode(false);
    void askPrompt(q);
  };

  const moreBtn = (
    <button
      type="button"
      className={`hud-icon-btn hud-more-btn ${menuOpen ? 'is-open' : ''}`}
      onClick={() => setMenuOpen((o) => !o)}
      title="More actions"
      aria-label="More actions"
      aria-expanded={menuOpen}
    >
      <svg width="15" height="15" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <circle cx="3.2" cy="8" r="1.35" />
        <circle cx="8" cy="8" r="1.35" />
        <circle cx="12.8" cy="8" r="1.35" />
      </svg>
    </button>
  );

  const waveBtn = (
    <button
      type="button"
      className={`hud-icon-btn hud-wave-pill ${liveActive ? 'is-active' : ''}`}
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
  );

  const cardsPill = deckMeta.count > 0 ? (
    <button
      type="button"
      className={`hud-cards-pill ${deckMeta.visible ? 'is-on' : ''}`}
      onClick={handleToggleCards}
      title={deckMeta.visible ? 'Hide visual cards' : 'Show visual cards'}
    >
      {deckMeta.count} {deckMeta.count === 1 ? 'card' : 'cards'}
    </button>
  ) : null;

  const microDrawer = menuOpen ? (
    <div ref={drawerRef} className="hud-more-drawer" role="menu" aria-label="Quick actions">
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          setMenuOpen(false);
          handleOpenLasso();
        }}
      >
        Circle
      </button>
      {hudMode === 'compact' ? (
        <button
          type="button"
          role="menuitem"
          onClick={() => transitionHudMode('expanded', true)}
        >
          Reader
        </button>
      ) : (
        latestKokoMsg && (
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              handleCopyText('latest', latestKokoMsg.text);
              setMenuOpen(false);
            }}
          >
            {copiedId === 'latest' ? 'Copied ✓' : 'Copy'}
          </button>
        )
      )}
      <button
        type="button"
        role="menuitem"
        onClick={() => transitionHudMode('collapsed', true)}
      >
        Orb
      </button>
      {liveActive && (
        <button
          type="button"
          role="menuitem"
          className={muted ? 'is-warn' : ''}
          onClick={() => {
            toggleMute();
            setMenuOpen(false);
          }}
        >
          {muted ? 'Unmute' : 'Mute'}
        </button>
      )}
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          setMenuOpen(false);
          handleOpenSettings();
        }}
      >
        Settings
      </button>
      <button
        type="button"
        role="menuitem"
        className="is-quiet"
        onClick={() => {
          setMenuOpen(false);
          handleDismiss();
        }}
      >
        Hide
      </button>
    </div>
  ) : null;

  return (
    <div
      className="hud-root"
      data-phase={phase}
      data-mode={hudMode}
      data-stealth={stealth ? 'true' : 'false'}
      onAnimationEnd={() => phase === 'enter' && setPhase('open')}
    >
      {hudMode !== 'collapsed' && microDrawer}

      {hudMode !== 'collapsed' && !menuOpen && selectionText && (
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

      {hudMode === 'compact' && !menuOpen && !selectionText && typingMode && !draft.trim() && (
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

      <div
        ref={shellRef}
        className={`hud-shell ${liveActive ? 'is-live' : ''}`}
        data-mode={hudMode}
      >
        {hudMode === 'collapsed' && (
          <div className="hud-orb-row">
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
                size={34}
              />
            </div>
            <button
              type="button"
              className="hud-orb-expand"
              onClick={() => transitionHudMode('compact', true)}
              title="Expand koko"
            >
              <span className={`hud-dot ${liveActive ? (muted ? 'is-muted' : 'is-live') : busy ? 'is-busy' : ''}`} />
              <span>{orbLabel}</span>
            </button>
            {waveBtn}
          </div>
        )}

        {hudMode === 'compact' && (
          <div className="hud-compact-row">
            <div
              className="hud-avatar-drag"
              title="Drag koko · double-click to collapse"
              onDoubleClick={() => transitionHudMode('collapsed', true)}
              onPointerDown={(e) => {
                if (e.button === 0 && !isPreview) startNativeDrag();
              }}
            >
              <KokoEyes
                mood={mood}
                gazeRef={activeGazeRef}
                audioLevelRef={audioLevelRef}
                bounceSignal={bounce}
                size={38}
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
                <span>{eyebrowState}</span>
                {cardsPill}
              </div>

              {typingMode ? (
                <form
                  className="hud-input-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    submitDraft(false);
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
                  <div className={`hud-caption is-slim ${isInterim ? 'is-interim' : ''}`}>{displayCaption}</div>
                  {canReadMore && (
                    <button
                      type="button"
                      className="hud-expand-hint"
                      onClick={(e) => {
                        e.stopPropagation();
                        transitionHudMode('expanded', true);
                      }}
                    >
                      More ↗
                    </button>
                  )}
                </>
              )}
            </div>

            <div className="hud-actions is-minimal">
              {waveBtn}
              {moreBtn}
            </div>
          </div>
        )}

        {hudMode === 'expanded' && (
          <div
            ref={expandedColRef}
            className="hud-expanded-col"
            style={expandedHeight ? { height: `${expandedHeight}px` } : undefined}
          >
            <header
              className="hud-exp-head"
              onPointerDown={(e) => {
                if ((e.target as HTMLElement).closest('button')) return;
                if (e.button === 0 && !isPreview) startNativeDrag();
              }}
            >
              <div className="hud-exp-brand">
                <KokoEyes
                  mood={mood}
                  gazeRef={activeGazeRef}
                  audioLevelRef={audioLevelRef}
                  bounceSignal={bounce}
                  size={30}
                />
                <div className="hud-exp-titles">
                  <div className="hud-eyebrow">
                    <span className={`hud-dot ${liveActive ? (muted ? 'is-muted' : 'is-live') : busy ? 'is-busy' : ''}`} />
                    <span>{topic}</span>
                    {cardsPill}
                  </div>
                </div>
              </div>
              <div className="hud-actions is-minimal">
                <button
                  type="button"
                  className="hud-icon-btn"
                  onClick={() => transitionHudMode('compact', true)}
                  title="Compact bar"
                  aria-label="Switch to compact bar"
                >
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M4 6l4 4 4-4" />
                  </svg>
                </button>
                {moreBtn}
              </div>
            </header>

            <div
              className="hud-reader"
              ref={readerRef}
              onScroll={() => {
                const el = readerRef.current;
                if (!el) return;
                const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
                userScrolledUpRef.current = distFromBottom > 36;
              }}
            >
              {messages.length === 0 ? (
                <article className="hud-turn is-koko">
                  <div className="hud-turn-meta">
                    <span className="hud-turn-role">koko</span>
                  </div>
                  <div className="hud-turn-body">{renderFormattedBlocks(displayCaption)}</div>
                </article>
              ) : (
                messages.map((m) => (
                  <article key={m.id} className={`hud-turn is-${m.role}`}>
                    <div className="hud-turn-meta">
                      <span className="hud-turn-role">{m.role === 'user' ? 'You' : 'koko'}</span>
                      {m.interrupted && <span className="hud-interrupted-pill">Interrupted</span>}
                      <button
                        type="button"
                        className="hud-turn-copy"
                        onClick={() => handleCopyText(m.id, m.text)}
                        aria-label="Copy message"
                      >
                        {copiedId === m.id ? '✓' : 'Copy'}
                      </button>
                    </div>
                    <div className="hud-turn-body">{renderFormattedBlocks(m.text)}</div>
                  </article>
                ))
              )}
              {isInterim && <div className="hud-turn-interim">{caption}</div>}
            </div>

            <form
              className="hud-composer"
              onSubmit={(e) => {
                e.preventDefault();
                submitDraft(true);
              }}
            >
              <input
                ref={composerRef}
                type="text"
                className="hud-composer-input"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                placeholder={liveActive ? 'Interrupt or type a follow-up…' : 'Ask a follow-up or cut in anytime…'}
                aria-label="Follow-up prompt"
              />
              {draft.trim() ? (
                <button type="submit" className="hud-send-btn" title="Send" aria-label="Send message">
                  ↑
                </button>
              ) : (
                waveBtn
              )}
            </form>
          </div>
        )}
      </div>
    </div>
  );
}
