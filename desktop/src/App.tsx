import { useCallback, useEffect, useRef, useState } from 'react';
import { FloatingCapsule } from './components/FloatingCapsule';
import { LassoOverlay } from './components/LassoOverlay';
import { VisualStage } from './components/VisualStage';
import { SettingsDrawer, type AgyStatus } from './components/SettingsDrawer';
import { PreviewHarness } from './components/PreviewHarness';
import { ActionBeacon, type ActionBeaconData } from './components/ActionBeacon';
import { ScreenAnnotations, type ScreenAnnotation } from './components/ScreenAnnotations';
import { QuickSelectionBar, type QuickSelectionData } from './components/QuickSelectionBar';
import { DEMO_SCENARIOS, type DemoScenario } from './lib/demoDecks';
import { FreeVoiceEngine, LiveAudioPlayer, LiveMicCapture } from './lib/liveAudio';
import { useKokoMotion, type DockMode } from './hooks/useKokoMotion';
import type { AppSettings, EyeMood, HitRect, TokenLedger, VisualDeck } from './lib/schema';

const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const DEFAULT_SETTINGS: AppSettings = {
  ai_backend: 'auto',
  agy_model: '',
  model_tier: 'saver',
  default_mode: 'silent',
  voice_name: 'Kore',
  daily_budget_usd: 1.0,
  allow_mcp_control: true,
  allow_mcp_input: false,
  allow_agent_actions: true,
  shortcut: 'Ctrl+Shift+K',
  credit_pool_usd: 80.0,
};

const DEFAULT_USAGE: TokenLedger = {
  today_date: new Date().toISOString().slice(0, 10),
  today_input_tokens: 1840,
  today_output_tokens: 720,
  today_usd: 0.0024,
  lifetime_input_tokens: 48200,
  lifetime_output_tokens: 19400,
  lifetime_usd: 0.0486,
  calls_today: 3,
  cache_hits: 5,
  skipped_unchanged_screens: 9,
};

const PREVIEW_ANNOTATIONS: Record<string, ScreenAnnotation[]> = {
  contract: [
    { kind: 'arrow', x: 248, y: 492, x2: 374, y2: 438, label: '+142% auto-jump' },
    { kind: 'pin', x: 76, y: 492, label: '30d opt-out' },
  ],
  code: [
    { kind: 'box', x: 56, y: 310, w: 322, h: 66, label: 'Serial await loop' },
    { kind: 'pin', x: 76, y: 446, label: '2,410 ms spike' },
  ],
  budget: [
    { kind: 'circle', x: 392, y: 316, r: 24, label: '8% APR' },
  ],
  mcp: [
    { kind: 'pin', x: 76, y: 274, label: '0-img inspect' },
    { kind: 'arrow', x: 224, y: 418, x2: 336, y2: 354, label: 'Live vector draw' },
  ],
};

const PREVIEW_SELECTIONS: Record<string, string> = {
  contract: 'this Agreement renews for successive twelve-month terms at the prevailing Standard Tier rate of $29/mo billed annually.',
  code: 'for (const file of items) { results.push(await uploadOne(file)); }',
  budget: 'Monthly Deposit $150 at 8.0% annual return over 5 years (Total Contributed $9,000)',
  mcp: 'koko_annotate({ items: [{ kind: "arrow", x: 120, y: 410, x2: 295, y2: 335 }] })',
};

export function App() {
  const inTauri = isTauri();
  const [uiMode, setUiMode] = useState<DockMode>(inTauri ? 'orb' : 'bar');
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [usage, setUsage] = useState<TokenLedger>(DEFAULT_USAGE);
  const [hasKey, setHasKey] = useState(false);
  const [agyStatus, setAgyStatus] = useState<AgyStatus | null>(
    inTauri
      ? null
      : {
          installed: true,
          path: 'C:\\Users\\you\\AppData\\Local\\Programs\\Antigravity\\agy.cmd',
          version: 'stream-json',
          mcp_config_path: '~/.gemini/config/mcp_config.json',
          mcp_connected: false,
          bundled_mcp_path: 'C:\\koko\\koko-mcp.mjs',
        }
  );
  const [bridgeInfo, setBridgeInfo] = useState<{
    port: number;
    url: string;
    token_path: string;
    token_preview: string;
  } | null>({
    port: 47821,
    url: 'http://127.0.0.1:47821',
    token_path: '%LOCALAPPDATA%\\koko\\bridge.token',
    token_preview: 'local…',
  });

  const [activeScenario, setActiveScenario] = useState<DemoScenario>(DEMO_SCENARIOS[0]);
  const [deck, setDeck] = useState<VisualDeck | null>(inTauri ? null : DEMO_SCENARIOS[0].deck);
  const [lassoActive, setLassoActive] = useState(false);
  const [lassoRect, setLassoRect] = useState<HitRect | null>(inTauri ? null : DEMO_SCENARIOS[0].anchorRect);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [mood, setMood] = useState<EyeMood>(inTauri ? 'idle' : 'happy');
  const [statusLine, setStatusLine] = useState(
    inTauri ? 'Ask or command koko…' : DEMO_SCENARIOS[0].deck.say
  );
  const [busy, setBusy] = useState(false);
  const [mcpActive, setMcpActive] = useState(false);

  // Live Screen Annotations & Instant Text-Selection Quick-Action (v3)
  const [annotations, setAnnotations] = useState<ScreenAnnotation[]>(
    inTauri ? [] : PREVIEW_ANNOTATIONS.contract
  );
  const [annotBatchId, setAnnotBatchId] = useState(1);
  const annotTimerRef = useRef<number | null>(null);
  const [quickSel, setQuickSel] = useState<QuickSelectionData | null>(null);

  // Live Voice state
  const [livePhase, setLivePhase] = useState<'idle' | 'connecting' | 'listening' | 'speaking' | 'acting'>('idle');
  const [liveTranscript, setLiveTranscript] = useState('');
  const [muted, setMuted] = useState(false);

  // ZERO-LAG ref-based gaze & audio level (0 React re-renders on cursor movement or live voice RMS!)
  const audioLevelRef = useRef(0);
  const setAudioLevel = useCallback((lvl: number) => {
    audioLevelRef.current = lvl;
  }, []);
  const gazeRef = useRef<{ x: number; y: number } | null>(null);
  const focusHoldUntilRef = useRef(0);
  const [bounceSignal, setBounceSignal] = useState(0);
  const [beacon, setBeacon] = useState<ActionBeaconData | null>(null);
  const beaconTimerRef = useRef<number | null>(null);

  const micRef = useRef<LiveMicCapture | null>(null);
  const playerRef = useRef<LiveAudioPlayer | null>(null);
  const freeVoiceRef = useRef<FreeVoiceEngine | null>(null);
  const simLiveTimerRef = useRef<number | null>(null);
  const hitSyncRef = useRef<() => void>(() => {});

  const bump = useCallback(() => setBounceSignal((n) => n + 1), []);
  const motion = useKokoMotion(
    uiMode,
    gazeRef,
    bump,
    () => hitSyncRef.current()
  );

  const pushAnnotations = useCallback((items: ScreenAnnotation[], ttlSec = 14) => {
    setAnnotations(items);
    setAnnotBatchId((n) => n + 1);
    if (annotTimerRef.current) window.clearTimeout(annotTimerRef.current);
    if (items.length > 0 && ttlSec > 0) {
      annotTimerRef.current = window.setTimeout(() => {
        setAnnotations([]);
      }, ttlSec * 1000);
    }
  }, []);

  const showBeacon = useCallback((kind: ActionBeaconData['kind'], nx: number, ny: number, label: string) => {
    const x = (Math.max(0, Math.min(1000, nx)) / 1000) * window.innerWidth;
    const y = (Math.max(0, Math.min(1000, ny)) / 1000) * window.innerHeight;
    setBeacon({ id: Date.now(), kind, x, y, label });
    focusHoldUntilRef.current = performance.now() + 1800;
    gazeRef.current = { x, y };
    if (beaconTimerRef.current) window.clearTimeout(beaconTimerRef.current);
    beaconTimerRef.current = window.setTimeout(() => setBeacon(null), 1650);
  }, []);

  const handleFocusPoint = useCallback((pt: { x: number; y: number } | null) => {
    if (pt) {
      focusHoldUntilRef.current = performance.now() + 900;
      gazeRef.current = pt;
    } else {
      focusHoldUntilRef.current = 0;
    }
  }, []);

  const stopLive = useCallback(async () => {
    if (simLiveTimerRef.current) {
      window.clearInterval(simLiveTimerRef.current);
      simLiveTimerRef.current = null;
    }
    micRef.current?.stop();
    micRef.current = null;
    playerRef.current?.close();
    playerRef.current = null;
    freeVoiceRef.current?.stop();
    freeVoiceRef.current = null;
    setLivePhase('idle');
    setLiveTranscript('');
    setAudioLevel(0);
    setMuted(false);
    setMood('idle');
    setUiMode('bar');
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('live_stop').catch(() => {});
    }
  }, [inTauri]);

  const startLive = useCallback(async () => {
    setSettingsOpen(false);
    setQuickSel(null);
    setUiMode('live');
    setLivePhase('connecting');
    setLiveTranscript('');
    setMood('listening');
    bump();

    if (!inTauri) {
      setTimeout(() => {
        setLivePhase('listening');
        setLiveTranscript('Listening · say "click…" or ask');
        setMood('listening');
      }, 280);
      let tick = 0;
      simLiveTimerRef.current = window.setInterval(() => {
        tick++;
        setAudioLevel(0.22 + 0.58 * Math.abs(Math.sin(tick * 0.65)));
        if (tick === 10) {
          setLivePhase('acting');
          setLiveTranscript('Clause 4.2…');
          motion.glideTo(activeScenario.anchorRect.x, activeScenario.anchorRect.y + activeScenario.anchorRect.h + 18, 'live');
          showBeacon('click', 175, 310, 'Clause 4.2');
        }
        if (tick === 16) {
          setLivePhase('speaking');
          setLiveTranscript('Save $612 in 30d');
          setMood('happy');
        }
        if (tick === 24) {
          setLivePhase('listening');
          setLiveTranscript('Listening…');
          setMood('listening');
          tick = 0;
        }
      }, 220);
      return;
    }

    // If running on Antigravity Quota (or no Gemini API key yet), use Smart Duplex FreeVoiceEngine -> warm `agy`!
    const useAgyVoice = settings.ai_backend === 'antigravity' || (settings.ai_backend === 'auto' && !hasKey);
    if (useAgyVoice) {
      const fv = new FreeVoiceEngine();
      freeVoiceRef.current = fv;
      let turnSeq = 0;

      const started = fv.start(
        (interim) => {
          setLiveTranscript(interim.slice(0, 36));
        },
        async (spoken) => {
          const lower = spoken.toLowerCase().trim();
          // 0ms / 0-token instant local voice fast-path commands
          if (lower === 'stop' || lower === 'cancel' || lower === 'be quiet' || lower === 'shut up') {
            turnSeq++;
            fv.interruptSpeech();
            setLivePhase('listening');
            setLiveTranscript('Listening…');
            setMood('listening');
            return;
          }
          if (lower === 'clear' || lower === 'clear screen' || lower === 'close cards' || lower === 'hide') {
            setDeck(null);
            setAnnotations([]);
            setQuickSel(null);
            setLivePhase('listening');
            setLiveTranscript('Cleared · Listening');
            setMood('listening');
            bump();
            return;
          }
          if (lower.includes('circle screen') || lower.includes('select area')) {
            setLassoActive(true);
            setMood('scanning');
            bump();
            return;
          }

          const myTurn = ++turnSeq;
          setLivePhase('acting');
          setLiveTranscript(spoken.slice(0, 36));
          setMood('thinking');
          try {
            const { invoke } = await import('@tauri-apps/api/core');
            const res = await invoke<{ deck: VisualDeck }>('ask_koko', {
              req: { prompt: spoken, mode: 'voice' },
            });
            // If user barged in with a newer command while this ran, discard stale reply!
            if (myTurn !== turnSeq) return;
            setDeck({ ...res.deck, anchorRect: lassoRect || undefined });
            const reply = res.deck.say || res.deck.topic;
            setStatusLine(reply);
            setLivePhase('speaking');
            setLiveTranscript(reply.slice(0, 36));
            setMood('happy');
            bump();
            fv.speak(reply, setAudioLevel, () => {
              if (myTurn !== turnSeq) return;
              setLivePhase('listening');
              setLiveTranscript('Listening · speak anytime');
              setMood('listening');
            });
          } catch (err) {
            if (myTurn !== turnSeq) return;
            const msg = String(err);
            setStatusLine(msg.slice(0, 72));
            setLivePhase('listening');
            setLiveTranscript(msg.slice(0, 34));
            setMood('alert');
            if (msg.includes('AGY_NOT_FOUND')) setSettingsOpen(true);
          }
        },
        setAudioLevel,
        (errMsg) => {
          setStatusLine(errMsg);
          void stopLive();
        },
        () => {
          // Instant barge-in callback: user interrupted Koko mid-sentence
          turnSeq++;
          setLivePhase('listening');
          setMood('listening');
          bump();
        }
      );
      if (started) {
        setLivePhase('listening');
        setLiveTranscript('Listening · speak anytime');
      }
      return;
    }

    try {
      const { invoke } = await import('@tauri-apps/api/core');
      playerRef.current = new LiveAudioPlayer();
      await invoke('live_start');
      const mic = new LiveMicCapture();
      micRef.current = mic;
      await mic.start(
        (pcm_b64) => {
          void invoke('live_send_audio', { pcmB64: pcm_b64 }).catch(() => {});
        },
        (rms) => setAudioLevel(rms)
      );
    } catch (err) {
      const msg = String(err);
      await stopLive();
      if (msg.includes('NO_KEY')) {
        setSettingsOpen(true);
        setStatusLine('Paste Gemini key or switch Engine to Antigravity');
      } else {
        setStatusLine(msg.slice(0, 72));
      }
      setMood('alert');
    }
  }, [inTauri, bump, stopLive, motion, activeScenario.anchorRect, showBeacon, settings.ai_backend, hasKey, lassoRect]);

  const toggleLive = useCallback(() => {
    if (livePhase !== 'idle') {
      void stopLive();
    } else {
      void startLive();
    }
  }, [livePhase, startLive, stopLive]);

  // Event-driven [data-hit] clickable region sync (replaces laggy 50ms constant DOM polling!)
  useEffect(() => {
    if (!inTauri) return;
    let lastJson = '';
    let disposed = false;

    import('@tauri-apps/api/core').then(({ invoke }) => {
      if (disposed) return;
      const syncHits = () => {
        if (disposed) return;
        const rects: HitRect[] = Array.from(document.querySelectorAll('[data-hit="true"]'))
          .map((el) => {
            const r = el.getBoundingClientRect();
            return { x: r.left, y: r.top, w: r.width, h: r.height };
          })
          .filter((r) => r.w > 0 && r.h > 0);
        const json = JSON.stringify(rects);
        if (json !== lastJson) {
          lastJson = json;
          invoke('set_hit_regions', { rects }).catch(() => {});
        }
      };

      hitSyncRef.current = syncHits;
      syncHits();
      requestAnimationFrame(() => {
        syncHits();
        invoke('overlay_ready').catch(() => {});
      });
      window.addEventListener('resize', syncHits, { passive: true });
      return () => {
        window.removeEventListener('resize', syncHits);
      };
    });

    return () => {
      disposed = true;
    };
  }, [inTauri]);

  // Re-sync hit regions whenever visible interactive layers change (and gentle 250ms only while floating panels are open)
  useEffect(() => {
    if (!inTauri) return;
    const raf = requestAnimationFrame(() => hitSyncRef.current());
    const t = window.setTimeout(() => hitSyncRef.current(), 240);
    let slowInterval: number | undefined;
    if (deck || settingsOpen || quickSel || lassoActive) {
      slowInterval = window.setInterval(() => hitSyncRef.current(), 250);
    }
    return () => {
      cancelAnimationFrame(raf);
      window.clearTimeout(t);
      if (slowInterval !== undefined) window.clearInterval(slowInterval);
    };
  }, [inTauri, uiMode, deck, settingsOpen, quickSel, lassoActive, motion.dockedEdge, motion.peeking]);

  // Boot Tauri IPC settings, usage, key status, agy status, global cursor & v3 events
  useEffect(() => {
    if (!inTauri) return;
    const unsubs: (() => void)[] = [];
    (async () => {
      const { invoke } = await import('@tauri-apps/api/core');
      const { listen } = await import('@tauri-apps/api/event');

      const [s, u, hk, agy, bi] = await Promise.all([
        invoke<AppSettings>('get_settings').catch(() => DEFAULT_SETTINGS),
        invoke<TokenLedger>('get_usage').catch(() => DEFAULT_USAGE),
        invoke<boolean>('has_api_key').catch(() => false),
        invoke<AgyStatus>('detect_agy').catch(() => null),
        invoke<typeof bridgeInfo>('get_bridge_info').catch(() => null),
      ]);
      setSettings({ ...DEFAULT_SETTINGS, ...s });
      setUsage(u);
      setHasKey(hk);
      setAgyStatus(agy);
      if (bi) setBridgeInfo(bi);

      unsubs.push(
        // ZERO-LAG: writes straight to gazeRef without triggering React re-renders!
        await listen<{ x: number; y: number }>('koko://cursor', ({ payload }) => {
          if (performance.now() >= focusHoldUntilRef.current) {
            gazeRef.current = payload;
          }
        }),
        await listen<{ nx: number; ny: number; label?: string }>('koko://move', ({ payload }) => {
          const tx = (payload.nx / 1000) * window.innerWidth + 24;
          const ty = (payload.ny / 1000) * window.innerHeight - 24;
          motion.glideTo(tx, ty);
          if (payload.label) setStatusLine(payload.label);
          bump();
        }),
        await listen<{ items: ScreenAnnotation[]; ttl_sec?: number }>('koko://annotations', ({ payload }) => {
          pushAnnotations(payload.items || [], payload.ttl_sec ?? 14);
          setMood('happy');
          bump();
        }),
        await listen<{ text: string; x: number; y: number }>('koko://selection-quick', ({ payload }) => {
          setQuickSel(payload);
          focusHoldUntilRef.current = performance.now() + 1400;
          gazeRef.current = { x: payload.x, y: payload.y };
          motion.glideTo(payload.x + 174, payload.y - 24, uiMode);
          bump();
        }),
        await listen<{ step_type?: string; tool_name?: string; state?: string }>('koko://agy-step', ({ payload }) => {
          if (payload.tool_name) {
            setStatusLine(`agy → ${payload.tool_name}…`);
            setLiveTranscript(`agy → ${payload.tool_name}`);
          }
        }),
        await listen<{ kind: ActionBeaconData['kind']; nx: number; ny: number; label: string }>(
          'koko://action-ripple',
          ({ payload }) => {
            showBeacon(payload.kind, payload.nx, payload.ny, payload.label);
            setMood('scanning');
            bump();
          }
        ),
        await listen<{ active: boolean; phase: typeof livePhase; reason?: string }>(
          'koko://live-state',
          ({ payload }) => {
            setLivePhase(payload.active ? payload.phase : 'idle');
            if (payload.phase === 'speaking') setMood('happy');
            else if (payload.phase === 'acting') setMood('scanning');
            else if (payload.active) setMood('listening');
            if (!payload.active) {
              micRef.current?.stop();
              micRef.current = null;
              playerRef.current?.close();
              playerRef.current = null;
              setAudioLevel(0);
              setMood('idle');
              if (payload.reason) setStatusLine(payload.reason);
              setUiMode((m) => (m === 'live' ? 'bar' : m));
            }
          }
        ),
        await listen<{ data: string }>('koko://live-audio', ({ payload }) => {
          playerRef.current?.enqueuePcm24k(payload.data, (lvl) => setAudioLevel(lvl));
        }),
        await listen('koko://live-interrupted', () => {
          playerRef.current?.interrupt();
          setAudioLevel(0);
        }),
        await listen<{ role: string; text: string }>('koko://live-transcript', ({ payload }) => {
          setLiveTranscript(payload.text.slice(0, 44));
        }),
        await listen<VisualDeck>('koko://deck', ({ payload }) => {
          setDeck(payload);
          setStatusLine(payload.say || payload.topic);
          setMood(payload.source === 'mcp' ? 'mcp' : 'happy');
          bump();
        }),
        await listen<TokenLedger>('koko://usage', ({ payload }) => setUsage(payload)),
        await listen<AppSettings>('koko://settings', ({ payload }) => setSettings({ ...DEFAULT_SETTINGS, ...payload })),
        await listen<{ action: string; text?: string; mood?: EyeMood }>('koko://overlay-cmd', ({ payload }) => {
          if (payload.action === 'request_lasso') {
            setQuickSel(null);
            setLassoActive(true);
            setMood('scanning');
            bump();
          } else if (payload.action === 'toggle_live') {
            toggleLive();
          } else if (payload.action === 'open_settings') {
            setUiMode('bar');
            setSettingsOpen(true);
          } else if (payload.action === 'clear' || payload.action === 'abort') {
            setLassoActive(false);
            setDeck(null);
            setLassoRect(null);
            setQuickSel(null);
            setAnnotations([]);
            setMcpActive(false);
            setBusy(false);
            setMood('idle');
            setStatusLine('Ask or command koko…');
          } else if (payload.action === 'status' && payload.text) {
            setStatusLine(payload.text);
          } else if (payload.action === 'mood' && payload.mood) {
            setMood(payload.mood);
          }
        }),
        await listen('koko://mcp-activity', () => {
          setMcpActive(true);
          setMood('mcp');
          bump();
        })
      );
    })();
    return () => {
      unsubs.forEach((fn) => fn());
    };
  }, [inTauri, bump, motion, pushAnnotations, showBeacon, toggleLive, uiMode]);

  // Browser preview pointer tracking (ref-driven, 0 React re-renders!)
  useEffect(() => {
    if (inTauri) return;
    const onMove = (e: PointerEvent) => {
      if (e.pointerType === 'mouse' && !lassoActive && performance.now() >= focusHoldUntilRef.current) {
        gazeRef.current = { x: e.clientX, y: e.clientY };
      }
    };
    window.addEventListener('pointermove', onMove, { passive: true });
    return () => window.removeEventListener('pointermove', onMove);
  }, [inTauri, lassoActive]);

  const triggerPreviewQuickSelection = useCallback(() => {
    const sample = PREVIEW_SELECTIONS[activeScenario.id] || PREVIEW_SELECTIONS.contract;
    const x = activeScenario.anchorRect.x + activeScenario.anchorRect.w * 0.55;
    const y = activeScenario.anchorRect.y + activeScenario.anchorRect.h * 0.7;
    setQuickSel({ text: sample, x, y });
    gazeRef.current = { x, y };
    focusHoldUntilRef.current = performance.now() + 1200;
    bump();
  }, [activeScenario, bump]);

  // Escape, Ctrl+Shift+K, Ctrl+Shift+L, Ctrl+Shift+E, Ctrl+Shift+Q ergonomics
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (settingsOpen) setSettingsOpen(false);
        else if (quickSel) setQuickSel(null);
        else if (lassoActive) {
          setLassoActive(false);
          setMood(deck ? 'happy' : 'idle');
        } else if (busy && inTauri) {
          import('@tauri-apps/api/core').then(({ invoke }) => invoke('abort_agent').catch(() => {}));
        } else if (deck || annotations.length > 0) {
          setDeck(null);
          setLassoRect(null);
          setAnnotations([]);
          setMood('idle');
        }
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setQuickSel(null);
        setLassoActive(true);
        setMood('scanning');
        bump();
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'l') {
        e.preventDefault();
        toggleLive();
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'e' && !inTauri) {
        e.preventDefault();
        triggerPreviewQuickSelection();
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'q' && inTauri) {
        e.preventDefault();
        import('@tauri-apps/api/core').then(({ invoke }) => invoke('quit_app').catch(() => {}));
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [settingsOpen, quickSel, lassoActive, deck, annotations.length, busy, bump, inTauri, toggleLive, triggerPreviewQuickSelection]);

  const handleStartLasso = async () => {
    setSettingsOpen(false);
    setQuickSel(null);
    setLassoActive(true);
    setMood('scanning');
    bump();
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      invoke('begin_lasso').catch(() => {});
    }
  };

  const handleAsk = async (prompt: string, opts?: { skipCapture?: boolean }) => {
    setBusy(true);
    setQuickSel(null);
    setMood('thinking');
    setStatusLine(opts?.skipCapture ? '0-img quick ask…' : prompt);
    bump();

    if (inTauri) {
      try {
        const { invoke } = await import('@tauri-apps/api/core');
        const res = await invoke<{
          deck: VisualDeck;
          cached: boolean;
          cost_usd: number;
          model_used: string;
        }>('ask_koko', {
          req: {
            prompt,
            mode: livePhase !== 'idle' ? 'voice' : 'silent',
            skip_capture: opts?.skipCapture ?? false,
          },
        });
        setDeck({ ...res.deck, anchorRect: lassoRect || undefined });
        setStatusLine(
          res.cached
            ? `${res.deck.say} (0 tok cache)`
            : `${res.deck.say}`
        );
        setMood('happy');
        bump();
      } catch (err) {
        const msg = String(err);
        if (msg.includes('NO_KEY') || msg.includes('AGY_NOT_FOUND')) {
          setSettingsOpen(true);
          setStatusLine(
            msg.includes('AGY_NOT_FOUND')
              ? 'Install Antigravity CLI (agy) or paste Gemini key'
              : 'Paste Gemini key or switch Engine to Antigravity'
          );
        } else {
          setStatusLine(msg.slice(0, 72));
        }
        setMood('alert');
      } finally {
        setBusy(false);
      }
      return;
    }

    // Browser preview simulation
    setTimeout(() => {
      const lower = prompt.toLowerCase();
      if (lower.includes('click') || lower.includes('open') || lower.includes('type')) {
        showBeacon('click', 310, 320, `Simulating: ${prompt.slice(0, 26)}`);
      }
      const target = lower.includes('code') || lower.includes('async') || lower.includes('loop')
        ? DEMO_SCENARIOS[1]
        : lower.includes('budget') || lower.includes('formula') || lower.includes('save')
          ? DEMO_SCENARIOS[2]
          : lower.includes('mcp') || lower.includes('antigravity')
            ? DEMO_SCENARIOS[3]
            : activeScenario;
      setActiveScenario(target);
      setLassoRect(target.anchorRect);
      pushAnnotations(PREVIEW_ANNOTATIONS[target.id] || [], 0);
      motion.glideBesideRect(target.anchorRect);
      setDeck({ ...target.deck, id: `ask-${Date.now()}` });
      setStatusLine(opts?.skipCapture ? `${target.deck.say} (0 img tok)` : target.deck.say);
      setMcpActive(target.id === 'mcp');
      setMood(target.id === 'mcp' ? 'mcp' : 'happy');
      setUsage((u) => ({ ...u, cache_hits: u.cache_hits + 1 }));
      setBusy(false);
      bump();
    }, 260);
  };

  const handleFinishLasso = async (rect: HitRect) => {
    setLassoActive(false);
    setLassoRect(rect);
    setUiMode('bar');
    motion.glideBesideRect(rect);
    setMood('thinking');
    setStatusLine('Reading circled area…');
    bump();

    if (inTauri) {
      try {
        const { invoke } = await import('@tauri-apps/api/core');
        await invoke('finish_lasso', { rect });
        await handleAsk('Explain what I just circled with sharp visuals, concise copy, and check any math.');
      } catch (err) {
        setMood('alert');
        setStatusLine(String(err).slice(0, 72));
      }
      return;
    }

    setTimeout(() => {
      setDeck({ ...activeScenario.deck, id: `lasso-${Date.now()}`, anchorRect: rect });
      setStatusLine(activeScenario.deck.say);
      setMood(activeScenario.id === 'mcp' ? 'mcp' : 'happy');
      bump();
    }, 280);
  };

  const handleSelectScenario = (sc: DemoScenario) => {
    setActiveScenario(sc);
    setQuickSel(null);
    setLassoRect(sc.anchorRect);
    pushAnnotations(PREVIEW_ANNOTATIONS[sc.id] || [], 0);
    setDeck({ ...sc.deck, id: `sc-${sc.id}-${Date.now()}` });
    setStatusLine(sc.deck.say);
    setMcpActive(sc.id === 'mcp');
    setMood(sc.id === 'mcp' ? 'mcp' : 'happy');
    bump();
  };

  const handleSaveSettings = async (next: AppSettings) => {
    setSettings(next);
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('save_settings', { settings: next }).catch(() => {});
    }
  };

  const handleConnectMcp = async (): Promise<string> => {
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      const res = await invoke<{ config_path: string; message: string }>('connect_koko_mcp');
      const fresh = await invoke<AgyStatus>('detect_agy').catch(() => null);
      if (fresh) setAgyStatus(fresh);
      bump();
      return res.message;
    }
    setAgyStatus((prev) => (prev ? { ...prev, mcp_connected: true } : prev));
    bump();
    return 'Saved `koko` MCP server into ~/.gemini/config/mcp_config.json (preview)';
  };

  const handleResetAgySession = async () => {
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('reset_agy_session').catch(() => {});
    }
    setStatusLine('Started fresh warm Antigravity session');
    bump();
  };

  const handleToggleActions = () => {
    void handleSaveSettings({ ...settings, allow_agent_actions: !settings.allow_agent_actions });
    setStatusLine(!settings.allow_agent_actions ? 'Screen actions armed' : 'Read-only visual mode');
    bump();
  };

  const handleToggleMute = () => {
    const next = !muted;
    setMuted(next);
    micRef.current?.setMuted(next);
    freeVoiceRef.current?.setMuted(next);
    bump();
  };

  const handleLookNow = async () => {
    showBeacon('focus', 500, 380, 'Capturing fresh screen frame');
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('live_send_frame_now').catch(() => {});
    }
  };

  const handleSaveKey = async (key: string) => {
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('save_api_key', { key });
    }
    setHasKey(true);
    setStatusLine('API key saved in Credential Manager');
    setMood('happy');
    bump();
  };

  const handleClearMemory = async () => {
    if (inTauri) {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('clear_memory').catch(() => {});
    }
    setStatusLine('Cleared 24h local memory');
    bump();
  };

  const handleDemoEdgeDock = () => {
    setUiMode('orb');
    requestAnimationFrame(() => motion.dockToEdge('right'));
    bump();
  };

  return (
    <div className={`koko-root ${inTauri ? 'is-transparent' : 'is-preview'}`}>
      {!inTauri && (
        <PreviewHarness
          activeScenario={activeScenario}
          onSelectScenario={handleSelectScenario}
          onDemoQuickSelect={triggerPreviewQuickSelection}
          onDemoEdgeDock={handleDemoEdgeDock}
          lassoRect={lassoActive ? null : lassoRect}
        />
      )}

      {/* Click-through Live Screen Drawing / Spatial Annotations (arrows, rings, boxes, pins) */}
      <ScreenAnnotations items={annotations} batchId={annotBatchId} />

      {deck && (
        <VisualStage
          deck={deck}
          dockRect={motion.dockRect}
          onAction={(p) => handleAsk(p)}
          onFocusPoint={handleFocusPoint}
        />
      )}

      {/* Instant Ctrl+Shift+E Text-Selection Quick-Action Bar (0 screenshot tokens) */}
      <QuickSelectionBar
        data={quickSel}
        onAction={(_label, prompt) => handleAsk(prompt, { skipCapture: true })}
        onDismiss={() => setQuickSel(null)}
      />

      <ActionBeacon beacon={beacon} />

      <LassoOverlay
        active={lassoActive}
        onComplete={handleFinishLasso}
        onCancel={() => {
          setLassoActive(false);
          setMood(deck ? 'happy' : 'idle');
        }}
        onGazeMove={(pt) => {
          focusHoldUntilRef.current = performance.now() + 400;
          gazeRef.current = pt;
        }}
      />

      <FloatingCapsule
        uiMode={uiMode}
        dockRef={motion.dockRef}
        dockedEdge={motion.dockedEdge}
        peeking={motion.peeking}
        mood={mood}
        statusLine={statusLine}
        livePhase={livePhase}
        liveTranscript={liveTranscript}
        muted={muted}
        allowAgentActions={settings.allow_agent_actions}
        usage={usage}
        dailyCapUsd={settings.daily_budget_usd}
        mcpActive={mcpActive}
        gazeRef={gazeRef}
        audioLevelRef={audioLevelRef}
        bounceSignal={bounceSignal}
        busy={busy}
        hasDeck={Boolean(deck) || annotations.length > 0}
        bindDrag={motion.bindDrag}
        onSetUiMode={setUiMode}
        onSubmitPrompt={(p) => handleAsk(p)}
        onStartLasso={handleStartLasso}
        onToggleLive={toggleLive}
        onToggleMute={handleToggleMute}
        onLookNow={handleLookNow}
        onToggleActions={handleToggleActions}
        onOpenSettings={() => setSettingsOpen(true)}
        onClearDeck={() => {
          setDeck(null);
          setLassoRect(null);
          setAnnotations([]);
          setQuickSel(null);
          setMcpActive(false);
          setMood('idle');
          if (inTauri) {
            import('@tauri-apps/api/core').then(({ invoke }) => invoke('clear_deck').catch(() => {}));
          }
        }}
      />

      <SettingsDrawer
        open={settingsOpen}
        settings={settings}
        usage={usage}
        hasKey={hasKey}
        agyStatus={agyStatus}
        bridgeInfo={bridgeInfo}
        onClose={() => setSettingsOpen(false)}
        onSaveSettings={handleSaveSettings}
        onSaveKey={handleSaveKey}
        onConnectMcp={handleConnectMcp}
        onResetAgySession={handleResetAgySession}
        onClearMemory={handleClearMemory}
        onQuit={
          inTauri
            ? () => {
                import('@tauri-apps/api/core').then(({ invoke }) => invoke('quit_app').catch(() => {}));
              }
            : undefined
        }
      />
    </div>
  );
}
