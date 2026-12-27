import { useEffect, useRef, useState } from 'react';
import { KokoEyes } from '../components/KokoEyes';
import { LiveAudioPlayer } from '../lib/liveAudio';
import { formatError, ipcInvoke, ipcListen, isTauri, startNativeDrag } from '../lib/ipc';
import {
  DEFAULT_SETTINGS,
  estimateQueriesForCredit,
  KOKO_VOICES,
  TIER_ESTIMATES,
  type AppSettings,
  type EyeMood,
  type TokenLedger,
} from '../lib/schema';

export interface AgyStatus {
  installed: boolean;
  path: string | null;
  version: string | null;
  mcp_config_path: string;
  mcp_connected?: boolean;
  bundled_mcp_path?: string | null;
}

export interface BridgeInfo {
  port: number;
  url: string;
  token_path: string;
  token_preview: string;
}

export interface SettingsWindowProps {
  previewMode?: 'onboarding' | 'settings';
  previewSettings?: AppSettings;
  previewUsage?: TokenLedger;
  previewHasKey?: boolean;
  onPreviewSettingsChange?: (s: AppSettings) => void;
  onPreviewComplete?: (s: AppSettings) => void;
}

const AI_STUDIO_URL = 'https://aistudio.google.com/apikey';

const FALLBACK_USAGE: TokenLedger = {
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

function ToggleSwitch({
  checked,
  onChange,
  ariaLabel,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  ariaLabel: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      className={`kk-switch ${checked ? 'is-on' : ''}`}
      onClick={() => onChange(!checked)}
    >
      <span className="kk-switch-thumb" />
    </button>
  );
}

function Tick() {
  return (
    <svg className="ob-tick" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M3 8.5l3.2 3L13 4.5" />
    </svg>
  );
}

function WinControls({ onClose, onMin }: { onClose: () => void; onMin: () => void }) {
  return (
    <div className="win-ctl">
      <button type="button" aria-label="Minimize" onClick={onMin}>
        <svg width="12" height="12" viewBox="0 0 12 12" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round"><path d="M2 6h8" /></svg>
      </button>
      <button type="button" aria-label="Close" className="is-close" onClick={onClose}>
        <svg width="12" height="12" viewBox="0 0 12 12" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round"><path d="M2.5 2.5l7 7M9.5 2.5l-7 7" /></svg>
      </button>
    </div>
  );
}

type WakeStatus = { state: string; detail: string };

export function SettingsWindow({
  previewMode,
  previewSettings,
  previewUsage,
  previewHasKey,
  onPreviewSettingsChange,
  onPreviewComplete,
}: SettingsWindowProps) {
  const isPreview = !isTauri() || Boolean(previewMode);
  const [settings, setSettings] = useState<AppSettings>(previewSettings ?? DEFAULT_SETTINGS);
  const [usage, setUsage] = useState<TokenLedger>(previewUsage ?? FALLBACK_USAGE);
  const [hasKey, setHasKey] = useState<boolean>(previewHasKey ?? false);
  const [agyStatus, setAgyStatus] = useState<AgyStatus | null>(null);
  const [bridgeInfo, setBridgeInfo] = useState<BridgeInfo | null>(null);
  const [loaded, setLoaded] = useState(isPreview);

  const [wizardMode, setWizardMode] = useState<boolean>(previewMode === 'onboarding');
  const [step, setStep] = useState(0);
  const [activeTab, setActiveTab] = useState<'general' | 'power'>('general');

  const [keyDraft, setKeyDraft] = useState('');
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyStatus, setKeyStatus] = useState<{ ok: boolean; msg: string } | null>(null);

  const [micHeard, setMicHeard] = useState(false);
  const [micError, setMicError] = useState<string | null>(null);
  const [micActive, setMicActive] = useState(false);
  const micBarRef = useRef<HTMLDivElement | null>(null);
  const audioLevelRef = useRef(0);
  const micCleanupRef = useRef<(() => void) | null>(null);

  const [previewingVoice, setPreviewingVoice] = useState<string | null>(null);
  const [voiceNotice, setVoiceNotice] = useState<string | null>(null);
  const playerRef = useRef<LiveAudioPlayer | null>(null);

  const [mcpBusy, setMcpBusy] = useState(false);
  const [mcpMsg, setMcpMsg] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [resetDone, setResetDone] = useState(false);
  const [memoryDone, setMemoryDone] = useState(false);
  const [bounce, setBounce] = useState(0);
  const [dir, setDir] = useState<1 | -1>(1);
  const [wakeStatus, setWakeStatus] = useState<WakeStatus>({ state: 'off', detail: '' });
  const [wakeHeard, setWakeHeard] = useState(false);

  const go = (n: number) => {
    setDir(n >= step ? 1 : -1);
    setStep(Math.max(0, Math.min(4, n)));
    setBounce((b) => b + 1);
  };
  const dragStart = (e: React.PointerEvent) => {
    if (e.button !== 0 || isPreview) return;
    if ((e.target as HTMLElement).closest('button,input,a,label,select')) return;
    startNativeDrag();
  };
  const closeWindow = () => {
    if (isPreview) return;
    void ipcInvoke('close_settings_window').catch(() => {});
  };
  const minimizeWindow = () => {
    if (isPreview) return;
    void ipcInvoke('minimize_settings_window').catch(() => {});
  };

  // Sync external preview mode switches
  useEffect(() => {
    if (previewMode) {
      setWizardMode(previewMode === 'onboarding');
      if (previewMode === 'onboarding') setStep(0);
    }
  }, [previewMode]);

  useEffect(() => {
    if (previewSettings) setSettings(previewSettings);
  }, [previewSettings]);

  // Initial native load
  useEffect(() => {
    if (isPreview) return;
    let alive = true;
    (async () => {
      try {
        const [s, u, hk, agy, bi] = await Promise.all([
          ipcInvoke<AppSettings>('get_settings'),
          ipcInvoke<TokenLedger>('get_usage'),
          ipcInvoke<boolean>('has_api_key'),
          ipcInvoke<AgyStatus>('detect_agy'),
          ipcInvoke<BridgeInfo>('get_bridge_info'),
        ]);
        if (!alive) return;
        const merged = { ...DEFAULT_SETTINGS, ...s };
        setSettings(merged);
        setUsage(u);
        setHasKey(hk);
        setAgyStatus(agy);
        setBridgeInfo(bi);
        setWizardMode(!merged.onboarding_complete);
      } catch {
        // fallback defaults
      } finally {
        if (alive) setLoaded(true);
      }
    })();

    const unlisteners: (() => void)[] = [];
    void ipcListen<AppSettings>('koko://settings', (next) => {
      if (alive) setSettings((prev) => ({ ...prev, ...next }));
    }).then((u) => unlisteners.push(u));
    void ipcInvoke<WakeStatus>('get_wake_status').then((st) => alive && setWakeStatus(st)).catch(() => {});
    void ipcListen<WakeStatus>('koko://wake-status', (st) => alive && setWakeStatus(st)).then((u) => unlisteners.push(u));
    void ipcListen<TokenLedger>('koko://usage', (next) => {
      if (alive) setUsage(next);
    }).then((u) => unlisteners.push(u));

    return () => {
      alive = false;
      unlisteners.forEach((fn) => fn());
    };
  }, [isPreview]);

  // Cleanup audio player on unmount
  useEffect(() => {
    return () => {
      micCleanupRef.current?.();
      playerRef.current?.close();
    };
  }, []);

  // Mic test lifecycle: ONLY active on Onboarding Step 2
  useEffect(() => {
    if (!wizardMode || step !== 2) {
      micCleanupRef.current?.();
      micCleanupRef.current = null;
      setMicActive(false);
      audioLevelRef.current = 0;
      if (micBarRef.current) micBarRef.current.style.transform = 'scaleX(0.03)';
      return;
    }

    let cancelled = false;
    let raf = 0;
    let stream: MediaStream | null = null;
    let ctx: AudioContext | null = null;

    if (!navigator.mediaDevices?.getUserMedia) {
      setMicError('Mic preview unavailable here — you can still continue.');
      return;
    }

    setMicError(null);
    navigator.mediaDevices
      .getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true }, video: false })
      .then((s) => {
        if (cancelled) {
          s.getTracks().forEach((t) => t.stop());
          return;
        }
        stream = s;
        ctx = new AudioContext();
        const src = ctx.createMediaStreamSource(s);
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        src.connect(analyser);
        const buf = new Uint8Array(analyser.frequencyBinCount);
        setMicActive(true);
        let peakCount = 0;

        const tick = () => {
          if (cancelled) return;
          analyser.getByteTimeDomainData(buf);
          let sq = 0;
          for (let i = 0; i < buf.length; i++) {
            const v = (buf[i] - 128) / 128;
            sq += v * v;
          }
          const rms = Math.sqrt(sq / buf.length);
          const norm = Math.min(1, rms * 7.5);
          audioLevelRef.current = norm;
          if (micBarRef.current) {
            micBarRef.current.style.transform = `scaleX(${Math.max(0.03, norm).toFixed(3)})`;
          }
          if (rms > 0.025) {
            peakCount++;
            if (peakCount > 6) setMicHeard(true);
          }
          raf = requestAnimationFrame(tick);
        };
        raf = requestAnimationFrame(tick);
      })
      .catch(() => {
        if (!cancelled) {
          setMicError(
            isPreview
              ? 'Preview mode — mic check runs automatically in koko on Windows.'
              : 'Microphone permission blocked. Allow mic access in Windows Settings → Privacy.'
          );
        }
      });

    const cleanup = () => {
      cancelled = true;
      cancelAnimationFrame(raf);
      stream?.getTracks().forEach((t) => t.stop());
      void ctx?.close().catch(() => {});
      audioLevelRef.current = 0;
    };
    micCleanupRef.current = cleanup;
    return cleanup;
  }, [wizardMode, step, isPreview]);

  // Live wake-word test on the last onboarding step (native listener, not WebView speech)
  useEffect(() => {
    if (!wizardMode || step !== 4 || isPreview) return;
    let alive = true;
    const un: (() => void)[] = [];
    setWakeHeard(false);
    void ipcInvoke('wake_test', { on: true }).catch(() => {});
    void ipcInvoke<WakeStatus>('get_wake_status')
      .then((st) => alive && setWakeStatus(st))
      .catch(() => {});
    void ipcListen<WakeStatus>('koko://wake-status', (st) => alive && setWakeStatus(st)).then((u) => un.push(u));
    void ipcListen('koko://wake-heard', () => {
      if (!alive) return;
      setWakeHeard(true);
      setBounce((b) => b + 1);
    }).then((u) => un.push(u));
    return () => {
      alive = false;
      un.forEach((f) => f());
      void ipcInvoke('wake_test', { on: false }).catch(() => {});
    };
  }, [wizardMode, step, isPreview]);

  const commitSettings = async (next: AppSettings) => {
    setSettings(next);
    if (isPreview) {
      onPreviewSettingsChange?.(next);
      return;
    }
    try {
      await ipcInvoke('save_settings', { settings: next });
    } catch {
      // ignore transient errors
    }
  };

  const handleOpenExternal = async (url: string) => {
    if (isPreview) {
      window.open(url, '_blank', 'noopener,noreferrer');
      return;
    }
    try {
      await ipcInvoke('open_external_url', { url });
    } catch {
      // ignore
    }
  };

  const handleVerifyAndSaveKey = async () => {
    const trimmed = keyDraft.trim();
    if (!trimmed && !hasKey) {
      setKeyStatus({ ok: false, msg: 'Paste your AIza… key from Google AI Studio first.' });
      return;
    }
    setKeyBusy(true);
    setKeyStatus(null);
    setBounce((b) => b + 1);
    if (isPreview) {
      window.setTimeout(() => {
        setHasKey(true);
        setKeyDraft('');
        setKeyStatus({ ok: true, msg: 'Verified · gemini-live-1 ready (preview)' });
        setKeyBusy(false);
      }, 360);
      return;
    }
    try {
      const modelOk = await ipcInvoke<string>('verify_api_key', { key: trimmed });
      if (trimmed) {
        await ipcInvoke('save_api_key', { key: trimmed });
        setHasKey(true);
        setKeyDraft('');
      }
      await commitSettings({ ...settings, ai_backend: 'gemini' });
      setKeyStatus({ ok: true, msg: `Connected · ${modelOk}` });
    } catch (err) {
      setKeyStatus({ ok: false, msg: formatError(err) });
    } finally {
      setKeyBusy(false);
    }
  };

  const handlePreviewVoice = async (voiceId: string) => {
    setVoiceNotice(null);
    setPreviewingVoice(voiceId);
    setBounce((b) => b + 1);
    await commitSettings({ ...settings, voice_name: voiceId });

    if (isPreview) {
      window.setTimeout(() => {
        setPreviewingVoice(null);
        setVoiceNotice(`Selected ${voiceId}. Live audio sample plays when your Gemini key is connected.`);
      }, 320);
      return;
    }

    if (!hasKey) {
      setPreviewingVoice(null);
      setVoiceNotice(`Selected ${voiceId} — add a Gemini key to hear a live sample.`);
      return;
    }

    try {
      const pcmB64 = await ipcInvoke<string>('preview_voice', { voiceName: voiceId });
      if (!playerRef.current) playerRef.current = new LiveAudioPlayer();
      playerRef.current.interrupt();
      playerRef.current.enqueuePcm24k(pcmB64, (lvl) => {
        audioLevelRef.current = lvl;
      });
    } catch (err) {
      setVoiceNotice(formatError(err));
    } finally {
      setPreviewingVoice(null);
    }
  };

  const handleFinishOnboarding = async () => {
    const finalSettings: AppSettings = {
      ...settings,
      user_name: settings.user_name.trim(),
      onboarding_complete: true,
    };
    setBounce((b) => b + 1);
    if (isPreview) {
      onPreviewComplete?.(finalSettings);
      setWizardMode(false);
      return;
    }
    try {
      await ipcInvoke('complete_onboarding', { settings: finalSettings });
      setWizardMode(false);
    } catch (err) {
      setKeyStatus({ ok: false, msg: formatError(err) });
    }
  };

  const handleOneClickMcp = async () => {
    setMcpBusy(true);
    setMcpMsg(null);
    if (isPreview) {
      window.setTimeout(() => {
        setAgyStatus((prev) => ({
          installed: prev?.installed ?? true,
          path: prev?.path ?? 'agy',
          version: prev?.version ?? 'stream-json',
          mcp_config_path: '~/.gemini/config/mcp_config.json',
          mcp_connected: true,
          bundled_mcp_path: 'C:\\Users\\you\\AppData\\Local\\Programs\\koko\\koko-mcp.mjs',
        }));
        setMcpMsg('Preview: written to ~/.gemini/config/mcp_config.json');
        setMcpBusy(false);
      }, 300);
      return;
    }
    try {
      const res = await ipcInvoke<{ config_path: string; server_path: string }>('connect_koko_mcp');
      setMcpMsg(`Connected in ${res.config_path}`);
      const agy = await ipcInvoke<AgyStatus>('detect_agy');
      setAgyStatus(agy);
    } catch (err) {
      setMcpMsg(formatError(err));
    } finally {
      setMcpBusy(false);
    }
  };

  const runway = estimateQueriesForCredit(settings.credit_pool_usd || 80, settings.model_tier);
  const scriptPath =
    agyStatus?.bundled_mcp_path || '%LOCALAPPDATA%\\Programs\\koko\\koko-mcp.mjs';
  const mcpConfigJson = JSON.stringify(
    {
      mcpServers: {
        koko: {
          command: 'node',
          args: [scriptPath],
          env: { KOKO_BRIDGE_URL: bridgeInfo?.url || 'http://127.0.0.1:47821' },
        },
      },
    },
    null,
    2
  );

  const eyeMood: EyeMood = wakeHeard
    ? 'happy'
    : keyBusy || mcpBusy
    ? 'thinking'
    : previewingVoice || micActive
      ? 'listening'
      : micHeard && step === 2
        ? 'happy'
        : 'idle';

  const firstName = settings.user_name.trim().split(/\s+/)[0] || '';

  if (!loaded) {
    return (
      <main className="native-settings-shell is-loading">
        <KokoEyes mood="idle" size={44} />
      </main>
    );
  }

  // ── Mode A: 5-Step Onboarding (paper + vermilion split, mirrors the landing page) ─────────
  if (wizardMode) {
    const canContinue =
      step === 0
        ? true
        : step === 1
          ? hasKey || settings.ai_backend === 'antigravity' || isPreview
          : true;
    const STEP_LABELS = ['Your name', 'Gemini key', 'Microphone', 'Voice', 'Wake word'];
    const wakeLive = wakeStatus.state === 'listening';
    const wakeErr = wakeStatus.state === 'error' || wakeStatus.state === 'unsupported';

    return (
      <main className="ob-shell">
        <aside className="ob-rail" onPointerDown={dragStart}>
          <div className="ob-mark" aria-label="koko">
            k<span>o</span>k<span>o</span>
          </div>
          <div className="ob-eyes">
            <KokoEyes mood={eyeMood} audioLevelRef={audioLevelRef} bounceSignal={bounce} size={104} />
          </div>
          <div className="ob-numeral" key={step} data-dir={dir}>
            <b>0{step + 1}</b>
            <i>/05</i>
          </div>
          <div className="ob-label" key={`l${step}`}>
            {STEP_LABELS[step]}
          </div>
          <ol className="ob-trail" aria-hidden="true">
            {STEP_LABELS.map((l, i) => (
              <li key={l} className={i === step ? 'is-now' : i < step ? 'is-done' : ''}>
                <span />
                {l}
              </li>
            ))}
          </ol>
        </aside>

        <section className="ob-main">
          <header className="ob-bar" onPointerDown={dragStart}>
            <span className="ob-bar-title">Setup</span>
            <WinControls onClose={closeWindow} onMin={minimizeWindow} />
          </header>

          <div className="ob-body" key={step} data-dir={dir}>
            {step === 0 && (
              <div className="ob-stage">
                <h1 className="ob-h1">
                  Hi. What should<br />I call you?
                </h1>
                <p className="ob-sub">
                  I live in your tray, look at your screen only when you ask, and talk back in real time.
                </p>
                <label className="ob-field">
                  <span>Your name</span>
                  <input
                    id="koko-name"
                    type="text"
                    autoFocus
                    value={settings.user_name}
                    onChange={(e) => setSettings({ ...settings, user_name: e.target.value })}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        void commitSettings({ ...settings, user_name: settings.user_name.trim() });
                        go(1);
                      }
                    }}
                    placeholder="Tunde, Maya, Alex…"
                  />
                  <em />
                </label>
                <p className={`ob-hello ${firstName ? 'is-in' : ''}`}>
                  Nice to meet you{firstName ? <>, <strong>{firstName}</strong></> : ''}.
                </p>
              </div>
            )}

            {step === 1 && (
              <div className="ob-stage">
                <h1 className="ob-h1">Plug in<br />your Gemini key.</h1>
                <p className="ob-sub">
                  It stays in Windows Credential Manager, on this PC only. You pay Google directly, at your own rate.
                </p>
                <ol className="ob-how">
                  <li>
                    <span>1</span>
                    <p>
                      Open{' '}
                      <button type="button" className="ob-link" onClick={() => handleOpenExternal(AI_STUDIO_URL)}>
                        Google AI Studio ↗
                      </button>
                    </p>
                  </li>
                  <li>
                    <span>2</span>
                    <p>Press <strong>Create API key</strong>, then copy it.</p>
                  </li>
                  <li>
                    <span>3</span>
                    <p>Paste it here.</p>
                  </li>
                </ol>
                <div className="ob-keyrow">
                  <label className="ob-field is-grow">
                    <span>API key</span>
                    <input
                      type="password"
                      value={keyDraft}
                      onChange={(e) => setKeyDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') void handleVerifyAndSaveKey();
                      }}
                      placeholder={hasKey ? 'Saved. Paste to replace' : 'AIzaSy…'}
                      aria-label="Gemini API Key"
                    />
                    <em />
                  </label>
                  <button
                    type="button"
                    className={`ob-btn is-ink ${keyBusy ? 'is-busy' : ''}`}
                    onClick={() => void handleVerifyAndSaveKey()}
                    disabled={keyBusy}
                  >
                    {keyBusy ? 'Checking' : hasKey && !keyDraft.trim() ? 'Verified' : 'Verify'}
                  </button>
                </div>
                {keyStatus ? (
                  <p className={`ob-note ${keyStatus.ok ? 'is-ok' : 'is-err'}`}>
                    {keyStatus.ok && <Tick />}
                    {keyStatus.msg}
                  </p>
                ) : hasKey ? (
                  <p className="ob-note is-ok">
                    <Tick />
                    Key saved securely.
                  </p>
                ) : null}
                <button
                  type="button"
                  className="ob-link is-quiet"
                  onClick={() => {
                    void commitSettings({ ...settings, ai_backend: 'antigravity' });
                    go(2);
                  }}
                >
                  No key? Use the Antigravity CLI instead →
                </button>
              </div>
            )}

            {step === 2 && (
              <div className="ob-stage">
                <h1 className="ob-h1">Say something.</h1>
                <p className="ob-sub">
                  A quick mic check. Nothing is recorded, sent or billed while you do this.
                </p>
                <div className={`ob-mic ${micHeard ? 'is-heard' : ''} ${micActive ? 'is-on' : ''}`}>
                  <div className="ob-mic-head">
                    <span className="ob-pulse" />
                    <strong>
                      {micHeard ? 'Loud and clear.' : micActive ? 'Listening…' : 'Opening microphone…'}
                    </strong>
                  </div>
                  <div className="ob-meter">
                    <div className="ob-meter-fill" ref={micBarRef} />
                  </div>
                  <p>
                    {micError
                      ? micError
                      : micHeard
                        ? 'Your mic works. Voice will feel instant.'
                        : 'Speak in your normal voice.'}
                  </p>
                </div>
                {isPreview && !micHeard && (
                  <button
                    type="button"
                    className="ob-btn is-line"
                    onClick={() => {
                      setMicHeard(true);
                      audioLevelRef.current = 0.7;
                      if (micBarRef.current) micBarRef.current.style.transform = 'scaleX(0.72)';
                    }}
                  >
                    Simulate mic signal
                  </button>
                )}
              </div>
            )}

            {step === 3 && (
              <div className="ob-stage">
                <h1 className="ob-h1">Pick a voice.</h1>
                <p className="ob-sub">Tap one to hear it. You can change it any time in Settings.</p>
                <div className="ob-voices">
                  {KOKO_VOICES.map((v) => {
                    const selected = settings.voice_name === v.id;
                    const playing = previewingVoice === v.id;
                    return (
                      <button
                        key={v.id}
                        type="button"
                        className={`ob-voice ${selected ? 'is-on' : ''} ${playing ? 'is-playing' : ''}`}
                        onClick={() => void handlePreviewVoice(v.id)}
                      >
                        <span className="ob-voice-top">
                          <strong>{v.id}</strong>
                          <span className="ob-eq" aria-hidden="true">
                            <i /><i /><i />
                          </span>
                        </span>
                        <span className="ob-voice-tone">{v.tone}</span>
                      </button>
                    );
                  })}
                </div>
                {voiceNotice && <p className="ob-note">{voiceNotice}</p>}
              </div>
            )}

            {step === 4 && (
              <div className="ob-stage">
                <h1 className="ob-h1">
                  Try it{firstName ? `, ${firstName}` : ''}.<br />
                  Say “Hey koko”.
                </h1>
                <div
                  className={`ob-wake ${wakeHeard ? 'is-heard' : wakeErr ? 'is-err' : wakeLive ? 'is-live' : ''}`}
                  role="status"
                >
                  <span className="ob-wake-orb" />
                  <div>
                    <strong>
                      {wakeHeard
                        ? 'I heard you.'
                        : wakeErr
                          ? 'Wake word is not available'
                          : wakeLive || isPreview
                            ? 'Listening for “Hey koko”…'
                            : 'Starting the listener…'}
                    </strong>
                    <p>
                      {wakeHeard
                        ? 'That is all it takes. I will wake up like that anywhere in Windows.'
                        : wakeErr
                          ? wakeStatus.detail || 'Use Ctrl+Alt+K instead.'
                          : 'Runs on your PC. Nothing is sent anywhere until you actually talk to me.'}
                    </p>
                  </div>
                  {isPreview && !wakeHeard && (
                    <button type="button" className="ob-btn is-line is-small" onClick={() => setWakeHeard(true)}>
                      Simulate
                    </button>
                  )}
                </div>

                <div className="ob-toggles">
                  <div className="ob-toggle">
                    <div>
                      <strong>Always listen for “Hey koko”</strong>
                      <span>On-device. Zero tokens until you speak to me.</span>
                    </div>
                    <ToggleSwitch
                      checked={settings.wake_word_enabled}
                      onChange={(v) => setSettings({ ...settings, wake_word_enabled: v })}
                      ariaLabel="Toggle wake word"
                    />
                  </div>
                  <div className="ob-toggle">
                    <div>
                      <strong>Start with Windows</strong>
                      <span>Wait silently in the tray after you sign in.</span>
                    </div>
                    <ToggleSwitch
                      checked={settings.start_with_windows}
                      onChange={(v) => setSettings({ ...settings, start_with_windows: v })}
                      ariaLabel="Toggle start with Windows"
                    />
                  </div>
                </div>

                <div className="ob-keys">
                  <span><kbd>Ctrl</kbd><kbd>Alt</kbd><kbd>K</kbd> talk</span>
                  <span><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>K</kbd> circle</span>
                  <span><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>E</kbd> explain text</span>
                  <span><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>Q</kbd> quit</span>
                </div>
              </div>
            )}
          </div>

          <footer className="ob-foot">
            <div className="ob-progress" aria-label={`Step ${step + 1} of 5`}>
              {[0, 1, 2, 3, 4].map((idx) => (
                <span key={idx} className={idx === step ? 'is-now' : idx < step ? 'is-done' : ''} />
              ))}
            </div>
            <div className="ob-actions">
              {step > 0 && (
                <button type="button" className="ob-btn is-text" onClick={() => go(step - 1)}>
                  Back
                </button>
              )}
              {step < 4 ? (
                <button
                  type="button"
                  className="ob-btn is-ink"
                  disabled={!canContinue}
                  onClick={() => {
                    if (step === 0) void commitSettings({ ...settings, user_name: settings.user_name.trim() });
                    go(step + 1);
                  }}
                >
                  {step === 2 && !micHeard ? 'Skip' : 'Continue'}
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="M3 8h10M9 4l4 4-4 4" /></svg>
                </button>
              ) : (
                <button type="button" className="ob-btn is-fire" onClick={() => void handleFinishOnboarding()}>
                  Finish setup
                </button>
              )}
            </div>
          </footer>
        </section>
      </main>
    );
  }

  // ── Mode B: Full Native Settings Window ────────────────────────────────────
  return (
    <main className="native-settings-shell">
      <header className="ns-header" onPointerDown={dragStart}>
        <div className="ns-header-left">
          <KokoEyes mood={eyeMood} audioLevelRef={audioLevelRef} bounceSignal={bounce} size={36} />
          <div>
            <h1 className="ns-title">koko settings</h1>
            <span className="ns-subtitle">
              {hasKey ? 'Gemini Live 1 connected' : agyStatus?.installed ? 'Antigravity CLI ready' : 'Add Gemini key to go live'}
            </span>
          </div>
        </div>
        <div className="ns-tabs" role="tablist">
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'general'}
            className={activeTab === 'general' ? 'is-active' : ''}
            onClick={() => setActiveTab('general')}
          >
            General
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'power'}
            className={activeTab === 'power' ? 'is-active' : ''}
            onClick={() => setActiveTab('power')}
          >
            Power &amp; MCP
          </button>
        </div>
        <WinControls onClose={closeWindow} onMin={minimizeWindow} />
      </header>

      <div className="ns-scroll">
        {activeTab === 'general' ? (
          <>
            <section className="ns-section">
              <label className="ns-label" htmlFor="settings-name">Your name</label>
              <input
                id="settings-name"
                type="text"
                className="ns-input"
                value={settings.user_name}
                onChange={(e) => setSettings({ ...settings, user_name: e.target.value })}
                onBlur={() => void commitSettings({ ...settings, user_name: settings.user_name.trim() })}
                placeholder="How koko greets you"
              />
            </section>

            <section className="ns-section">
              <div className="ns-row-between">
                <span className="ns-label">Gemini API key</span>
                <button
                  type="button"
                  className="ns-link"
                  onClick={() => handleOpenExternal(AI_STUDIO_URL)}
                >
                  AI Studio ↗
                </button>
              </div>
              <div className="ns-key-row">
                <input
                  type="password"
                  className="ns-input"
                  value={keyDraft}
                  onChange={(e) => setKeyDraft(e.target.value)}
                  placeholder={hasKey ? 'Stored in Credential Manager' : 'AIzaSy…'}
                  aria-label="Gemini API key"
                />
                <button
                  type="button"
                  className="ns-btn-vermilion"
                  onClick={() => void handleVerifyAndSaveKey()}
                  disabled={keyBusy}
                >
                  {keyBusy ? '…' : 'Verify'}
                </button>
              </div>
              {keyStatus && (
                <p className={`ns-feedback ${keyStatus.ok ? 'is-ok' : 'is-err'}`}>
                  {keyStatus.msg}
                </p>
              )}
            </section>

            <section className="ns-section">
              <div className="ns-row-between">
                <span className="ns-label">Voice</span>
                <span className="ns-mono-soft">Tap to preview</span>
              </div>
              <div className="voice-grid">
                {KOKO_VOICES.map((v) => {
                  const selected = settings.voice_name === v.id;
                  const playing = previewingVoice === v.id;
                  return (
                    <button
                      key={v.id}
                      type="button"
                      className={`voice-tile ${selected ? 'is-selected' : ''}`}
                      onClick={() => void handlePreviewVoice(v.id)}
                    >
                      <div className="voice-tile-top">
                        <strong>{v.id}</strong>
                        <span className="voice-play-dot">{playing ? '•••' : '▶'}</span>
                      </div>
                      <span className="voice-tone">{v.tone}</span>
                    </button>
                  );
                })}
              </div>
              {voiceNotice && <p className="ns-note">{voiceNotice}</p>}
            </section>

            <section className="ns-section toggle-stack">
              <div className="ns-toggle-row">
                <div>
                  <strong>Wake word (&ldquo;Hey koko&rdquo;)</strong>
                  <span className={wakeStatus.state === 'error' ? 'warn-txt' : ''}>
                    {wakeStatus.state === 'listening'
                      ? 'Listening on this PC right now'
                      : wakeStatus.state === 'error' || wakeStatus.state === 'unsupported'
                        ? wakeStatus.detail
                        : 'Summon hands-free, fully on-device'}
                  </span>
                </div>
                <ToggleSwitch
                  checked={settings.wake_word_enabled}
                  onChange={(v) => void commitSettings({ ...settings, wake_word_enabled: v })}
                  ariaLabel="Toggle wake word"
                />
              </div>
              <div className="ns-toggle-row">
                <div>
                  <strong>Start with Windows</strong>
                  <span>Quiet tray launch on sign-in</span>
                </div>
                <ToggleSwitch
                  checked={settings.start_with_windows}
                  onChange={(v) => void commitSettings({ ...settings, start_with_windows: v })}
                  ariaLabel="Toggle start with Windows"
                />
              </div>
            </section>

            <section className="ns-section shortcut-summary compact">
              <div className="shortcut-line">
                <span>Summon &amp; talk</span>
                <span className="kbd-group"><kbd>Ctrl</kbd><kbd>Alt</kbd><kbd>K</kbd></span>
              </div>
              <div className="shortcut-line">
                <span>Circle screen</span>
                <span className="kbd-group"><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>K</kbd></span>
              </div>
              <div className="shortcut-line">
                <span>Selection quick</span>
                <span className="kbd-group"><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>E</kbd></span>
              </div>
              <div className="shortcut-line">
                <span>Quit</span>
                <span className="kbd-group"><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>Q</kbd></span>
              </div>
            </section>
          </>
        ) : (
          <>
            <section className="ns-section">
              <span className="ns-label">AI engine</span>
              <div className="ns-seg-3">
                {(
                  [
                    ['gemini', 'Gemini Live', 'Fastest · API key'],
                    ['auto', 'Auto', 'Key → agy'],
                    ['antigravity', 'Antigravity', 'Local CLI quota'],
                  ] as const
                ).map(([id, title, sub]) => (
                  <button
                    key={id}
                    type="button"
                    className={`ns-tier-btn ${settings.ai_backend === id ? 'is-active' : ''}`}
                    onClick={() => void commitSettings({ ...settings, ai_backend: id })}
                  >
                    <strong>{title}</strong>
                    <span>{sub}</span>
                  </button>
                ))}
              </div>
              {settings.ai_backend === 'antigravity' && (
                <div className="ns-row-between" style={{ marginTop: 8 }}>
                  <span className="ns-mono-soft">
                    {agyStatus?.installed ? `Detected (${agyStatus.version || 'ready'})` : 'Install agy CLI to use quota'}
                  </span>
                  <button
                    type="button"
                    className="ns-btn-outline"
                    onClick={async () => {
                      if (!isPreview) await ipcInvoke('reset_agy_session');
                      setResetDone(true);
                      window.setTimeout(() => setResetDone(false), 1600);
                    }}
                  >
                    {resetDone ? 'Reset ✓' : 'New session'}
                  </button>
                </div>
              )}
            </section>

            <section className="ns-section">
              <div className="ns-row-between">
                <span className="ns-label">Model tier</span>
                <span className="ns-accent">
                  ${settings.credit_pool_usd.toFixed(0)} ≈ {runway.toLocaleString()} asks
                </span>
              </div>
              <div className="ns-seg-3">
                {(['saver', 'balanced', 'deep'] as const).map((tier) => (
                  <button
                    key={tier}
                    type="button"
                    className={`ns-tier-btn ${settings.model_tier === tier ? 'is-active' : ''}`}
                    onClick={() => void commitSettings({ ...settings, model_tier: tier })}
                  >
                    <strong>{TIER_ESTIMATES[tier].label.split(' · ')[0]}</strong>
                    <span>${TIER_ESTIMATES[tier].inRate.toFixed(2)}/${TIER_ESTIMATES[tier].outRate.toFixed(2)}</span>
                  </button>
                ))}
              </div>
            </section>

            <section className="ns-section">
              <div className="ns-row-between">
                <span className="ns-label">Daily budget cap</span>
                <span className="ns-accent">
                  ${usage.today_usd.toFixed(4)} / ${settings.daily_budget_usd.toFixed(2)}
                </span>
              </div>
              <input
                type="range"
                className="ns-range"
                min={0.1}
                max={5.0}
                step={0.1}
                value={settings.daily_budget_usd}
                onChange={(e) => void commitSettings({ ...settings, daily_budget_usd: Number(e.target.value) })}
              />
              <div className="ns-stats">
                <div><span>Calls</span><b>{usage.calls_today}</b></div>
                <div><span>Cache</span><b>{usage.cache_hits}</b></div>
                <div><span>Skipped</span><b>{usage.skipped_unchanged_screens}</b></div>
                <div><span>Lifetime</span><b>${usage.lifetime_usd.toFixed(4)}</b></div>
              </div>
            </section>

            <section className="ns-section toggle-stack">
              <div className="ns-toggle-row">
                <div>
                  <strong>Direct screen actions</strong>
                  <span>Allow voice/chat to click, type &amp; annotate</span>
                </div>
                <ToggleSwitch
                  checked={settings.allow_agent_actions}
                  onChange={(v) => void commitSettings({ ...settings, allow_agent_actions: v })}
                  ariaLabel="Toggle direct screen actions"
                />
              </div>
              <div className="ns-toggle-row">
                <div>
                  <strong>MCP screen &amp; visual bridge</strong>
                  <span>Let Antigravity/Claude read &amp; push cards</span>
                </div>
                <ToggleSwitch
                  checked={settings.allow_mcp_control}
                  onChange={(v) => void commitSettings({ ...settings, allow_mcp_control: v })}
                  ariaLabel="Toggle MCP control"
                />
              </div>
              <div className="ns-toggle-row">
                <div>
                  <strong>MCP mouse &amp; keyboard</strong>
                  <span className="warn-txt">Keep OFF unless actively automating</span>
                </div>
                <ToggleSwitch
                  checked={settings.allow_mcp_input}
                  onChange={(v) => void commitSettings({ ...settings, allow_mcp_input: v })}
                  ariaLabel="Toggle MCP OS input"
                />
              </div>
            </section>

            <section className="ns-section">
              <div className="ns-row-between">
                <span className="ns-label">Antigravity MCP</span>
                <span className={`ns-mono-soft ${agyStatus?.mcp_connected ? 'is-ok' : ''}`}>
                  {agyStatus?.mcp_connected ? 'Connected ✓' : `127.0.0.1:${bridgeInfo?.port ?? 47821}`}
                </span>
              </div>
              <button
                type="button"
                className={`btn-mcp-connect ${agyStatus?.mcp_connected ? 'is-connected' : ''}`}
                onClick={() => void handleOneClickMcp()}
                disabled={mcpBusy}
              >
                {mcpBusy
                  ? 'Connecting koko-mcp…'
                  : agyStatus?.mcp_connected
                    ? '✓ Re-sync koko-mcp to Antigravity'
                    : 'Connect koko-mcp to Antigravity (1-Click)'}
              </button>
              {mcpMsg && <p className="ns-note">{mcpMsg}</p>}
              <div className="ns-snippet">
                <pre>{mcpConfigJson}</pre>
                <button
                  type="button"
                  className="ns-btn-outline"
                  onClick={() => {
                    void navigator.clipboard?.writeText(mcpConfigJson);
                    setCopied(true);
                    window.setTimeout(() => setCopied(false), 1600);
                  }}
                >
                  {copied ? 'Copied!' : 'Copy JSON'}
                </button>
              </div>
            </section>

            <section className="ns-section ns-row-between">
              <button
                type="button"
                className="ns-btn-outline"
                onClick={async () => {
                  if (!isPreview) await ipcInvoke('clear_memory');
                  setMemoryDone(true);
                  window.setTimeout(() => setMemoryDone(false), 1600);
                }}
              >
                {memoryDone ? 'Memory cleared ✓' : 'Forget 24h memory'}
              </button>
              <span className="ns-mono-soft">Token diet: dHash + 60s sleep</span>
            </section>
          </>
        )}
      </div>

      <footer className="ns-footer">
        <button
          type="button"
          className="ns-btn-ghost"
          onClick={() => {
            setWizardMode(true);
            setStep(0);
          }}
        >
          Re-run setup
        </button>
        <button
          type="button"
          className="ns-btn-outline"
          onClick={() => {
            if (!isPreview) void ipcInvoke('quit_app');
          }}
        >
          Quit koko
        </button>
      </footer>
    </main>
  );
}
