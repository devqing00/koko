import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { SettingsWindow } from './windows/SettingsWindow';
import { HudWindow, type HudMessage, type HudMode } from './windows/HudWindow';
import { CardWindow } from './windows/CardWindow';
import { LassoWindow } from './windows/LassoWindow';
import { VisualStage } from './components/VisualStage';
import { ScreenAnnotations, type ScreenAnnotation, type ScreenRectPx } from './components/ScreenAnnotations';
import { ErrorBoundary } from './components/ErrorBoundary';
import { DEMO_SCENARIOS, type DemoScenario } from './lib/demoDecks';
import { isTauri } from './lib/ipc';
import { DEFAULT_SETTINGS, type AppSettings, type EyeMood } from './lib/schema';

type WindowRoute = 'settings' | 'hud' | 'card' | 'lasso';
type PreviewView = 'onboarding' | 'settings' | 'hud';

const PREVIEW_ANNOTATIONS: Record<string, ScreenAnnotation[]> = {
  contract: [
    {
      kind: 'callout',
      x: 432,
      y: 448,
      target_box: [368, 422, 134, 52],
      title: 'Auto-renew jump',
      label: 'Starter $12/mo jumps to $29/mo (+142%) unless you cancel 30 days ahead.',
    },
    {
      kind: 'text',
      x: 54,
      y: 595,
      title: 'Tip',
      label: 'Say "draft a non-renewal email" and koko handles it locally.',
    },
  ],
  code: [
    { kind: 'box', x: 48, y: 318, w: 332, h: 72, label: 'Serial await loop' },
    {
      kind: 'callout',
      x: 382,
      y: 356,
      target_box: [48, 318, 332, 72],
      title: '2,410 ms bottleneck',
      label: '20 uploads run one after another. Promise.all drops it to ~180 ms.',
    },
  ],
  budget: [
    {
      kind: 'callout',
      x: 446,
      y: 322,
      target_box: [376, 296, 140, 52],
      title: '8.0% APR',
      label: 'Compounded annually across 5 years = $10,560.',
    },
  ],
  mcp: [
    {
      kind: 'callout',
      x: 380,
      y: 280,
      target_box: [298, 250, 164, 60],
      title: 'UIA + Local Brain',
      label: 'Snaps arrows straight onto native Windows controls with zero guessing.',
    },
    {
      kind: 'text',
      x: 54,
      y: 595,
      title: '0-img inspect',
      label: 'Active window metadata takes ~45 tokens.',
    },
  ],
};

const PREVIEW_MESSAGES: Record<string, HudMessage[]> = {
  contract: [
    { id: 'c1', role: 'user', text: 'What is hidden in clause 4.2 of this renewal?', ts: Date.now() - 20000 },
    {
      id: 'c2',
      role: 'koko',
      text: [
        'Clause 4.2 has an **automatic 12-month renewal** with a sharp price jump from your starter plan:',
        '- Starter rate: `$12 / mo` → Auto-renew rate: `$29 / mo` (**+142%** billed annually)',
        '- Cancellation window: Written notice required at least **30 days prior** to anniversary',
        '- Total 12-month commitment if missed: **$348 / yr** instead of $144',
        '',
        'Want me to draft a 2-line non-renewal email you can send right now?',
      ].join('\n'),
      ts: Date.now() - 15000,
    },
  ],
  code: [
    { id: 'k1', role: 'user', text: 'Why is syncAll taking 2.4 seconds?', ts: Date.now() - 20000 },
    {
      id: 'k2',
      role: 'koko',
      text: [
        'Your loop runs **`await uploadOne(file)` sequentially**, so 20 uploads wait back-to-back (~120 ms each = 2,410 ms).',
        '1. Replace the `for..of` await loop with `Promise.all(items.map(uploadOne))`.',
        '2. If the server rate-limits, cap concurrency at 4–6 uploads with a small queue.',
        '3. Expected wall time drops from **2,410 ms → ~180 ms**.',
      ].join('\n'),
      ts: Date.now() - 14000,
    },
  ],
  budget: [
    { id: 'b1', role: 'user', text: 'Verify the 5-year deposit projection.', ts: Date.now() - 20000 },
    {
      id: 'b2',
      role: 'koko',
      text: [
        'At **$150/mo** (`$1,800/yr`) compounded annually at **8% APR** over 5 years:',
        '- Total contributed: **$9,000**',
        '- Projected balance: **$10,560** (+$1,560 compound interest)',
        '- Use the interactive sliders on the card to test bumping to $200/mo.',
      ].join('\n'),
      ts: Date.now() - 15000,
    },
  ],
  mcp: [
    { id: 'm1', role: 'user', text: 'Check whether koko-mcp is connected.', ts: Date.now() - 20000 },
    {
      id: 'm2',
      role: 'koko',
      text: [
        'The local **MCP bridge** is online at `127.0.0.1:47821` with zero extra token overhead for metadata checks:',
        '- `koko_screen_context` reads active window title in **~42 tokens** (0 images)',
        '- `koko_annotate` draws vermilion arrows & pins live over any open app',
        '- `koko_show_visual` pushes normalized descriptor cards into the corner',
      ].join('\n'),
      ts: Date.now() - 15000,
    },
  ],
};

function getWindowRoute(): WindowRoute {
  if (typeof window === 'undefined') return 'hud';
  const h = window.location.hash.toLowerCase();
  if (h.startsWith('#settings')) return 'settings';
  if (h.startsWith('#card')) return 'card';
  if (h.startsWith('#lasso')) return 'lasso';
  return 'hud';
}

function BrowserPreviewShowcase() {
  const [view, setView] = useState<PreviewView>('hud');
  const [hudMode, setHudMode] = useState<HudMode>('compact');
  const [scenario, setScenario] = useState<DemoScenario>(DEMO_SCENARIOS[0]);
  const [settings, setSettings] = useState<AppSettings>({
    ...DEFAULT_SETTINGS,
    user_name: 'Tunde',
    onboarding_complete: false,
  });
  const [mood, setMood] = useState<EyeMood>('happy');
  const [topic, setTopic] = useState(DEMO_SCENARIOS[0].deck.topic);
  const [caption, setCaption] = useState(DEMO_SCENARIOS[0].deck.say);
  const [messages, setMessages] = useState<HudMessage[]>(PREVIEW_MESSAGES.contract);
  const [selection, setSelection] = useState<string | null>(null);
  const [batchId, setBatchId] = useState(1);
  const gazeRef = useRef<{ x: number; y: number } | null>(null);
  const desktopRef = useRef<HTMLDivElement | null>(null);
  const [liveAnnotations, setLiveAnnotations] = useState<ScreenAnnotation[]>(PREVIEW_ANNOTATIONS[DEMO_SCENARIOS[0].id] ?? []);
  const [avoidRects, setAvoidRects] = useState<ScreenRectPx[]>([]);

  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      gazeRef.current = { x: e.clientX, y: e.clientY };
    };
    window.addEventListener('pointermove', onMove, { passive: true });
    return () => window.removeEventListener('pointermove', onMove);
  }, []);

  useLayoutEffect(() => {
    if (view !== 'hud') return;

    const measure = () => {
      const vw = Math.max(1, window.innerWidth);
      const vh = Math.max(1, window.innerHeight);
      const root = desktopRef.current;

      const nextAvoid: ScreenRectPx[] = [];
      const addRect = (el: Element | null) => {
        if (!el) return;
        const r = el.getBoundingClientRect();
        if (r.width > 1 && r.height > 1) {
          nextAvoid.push({ x: r.left, y: r.top, w: r.width, h: r.height });
        }
      };
      addRect(document.querySelector('.preview-switcher'));
      addRect(document.querySelector('.v4-preview-hud-dock .hud-shell'));
      if (root) {
        root.querySelectorAll('.v-card').forEach((card) => addRect(card));
      }
      setAvoidRects(nextAvoid);

      const base = PREVIEW_ANNOTATIONS[scenario.id] ?? [];
      const targetEl = root?.querySelector<HTMLElement>(`[data-annot-target="${scenario.id}"]`);
      if (targetEl) {
        const tr = targetEl.getBoundingClientRect();
        if (tr.width > 1 && tr.height > 1) {
          const pad = 3;
          const bx = Math.max(0, Math.min(995, ((tr.left - pad) / vw) * 1000));
          const by = Math.max(0, Math.min(995, ((tr.top - pad) / vh) * 1000));
          const bw = Math.max(10, Math.min(1000 - bx, ((tr.width + pad * 2) / vw) * 1000));
          const bh = Math.max(10, Math.min(1000 - by, ((tr.height + pad * 2) / vh) * 1000));
          setLiveAnnotations(
            base.map((it) => {
              if (it.kind === 'callout') {
                return {
                  ...it,
                  x: bx + bw * 0.5,
                  y: by + bh * 0.5,
                  target_box: [bx, by, bw, bh],
                };
              }
              if (it.kind === 'box') {
                return { ...it, x: bx, y: by, w: bw, h: bh };
              }
              return it;
            })
          );
          return;
        }
      }
      setLiveAnnotations(base);
    };

    measure();
    const raf1 = window.requestAnimationFrame(() => {
      measure();
    });
    const raf2 = window.requestAnimationFrame(() => {
      window.requestAnimationFrame(measure);
    });
    window.addEventListener('resize', measure, { passive: true });

    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(measure);
      const hudEl = document.querySelector('.v4-preview-hud-dock .hud-shell');
      if (hudEl) ro.observe(hudEl);
      desktopRef.current?.querySelectorAll('.v-card').forEach((card) => ro?.observe(card));
    }

    return () => {
      window.cancelAnimationFrame(raf1);
      window.cancelAnimationFrame(raf2);
      window.removeEventListener('resize', measure);
      ro?.disconnect();
    };
  }, [view, scenario.id, hudMode, selection, batchId]);

  const selectScenario = (sc: DemoScenario) => {
    setScenario(sc);
    setTopic(sc.deck.topic);
    setCaption(sc.deck.say);
    setMessages(PREVIEW_MESSAGES[sc.id] ?? PREVIEW_MESSAGES.contract);
    setMood(sc.id === 'mcp' ? 'mcp' : 'happy');
    setSelection(null);
    setBatchId((b) => b + 1);
  };

  const dockW = hudMode === 'collapsed' ? 164 : hudMode === 'expanded' ? 524 : 476;
  const dockH = hudMode === 'collapsed' ? 64 : hudMode === 'expanded' ? 460 : 168;

  return (
    <div className="v4-preview-stage">
      {/* Compact top mode switcher for previewing all Koko v2.5 native surfaces */}
      <nav className="preview-switcher v4-switcher" aria-label="Koko v2.5 Preview">
        <span className="ps-brand">koko v2.5 · native</span>
        <div className="ps-tabs">
          <button
            type="button"
            className={view === 'onboarding' ? 'is-active' : ''}
            onClick={() => setView('onboarding')}
          >
            Onboarding
          </button>
          <button
            type="button"
            className={view === 'settings' ? 'is-active' : ''}
            onClick={() => setView('settings')}
          >
            Settings
          </button>
          <button
            type="button"
            className={view === 'hud' ? 'is-active' : ''}
            onClick={() => setView('hud')}
          >
            Live HUD + Cards
          </button>
          {view === 'hud' && (
            <>
              <span className="ps-sep" />
              {(['collapsed', 'compact', 'expanded'] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  className={hudMode === m ? 'is-active' : ''}
                  onClick={() => setHudMode(m)}
                >
                  {m === 'collapsed' ? 'Orb' : m === 'compact' ? 'Compact' : 'Expanded'}
                </button>
              ))}
              <span className="ps-sep" />
              {DEMO_SCENARIOS.map((sc) => (
                <button
                  key={sc.id}
                  type="button"
                  className={sc.id === scenario.id ? 'is-active' : ''}
                  onClick={() => selectScenario(sc)}
                >
                  {sc.label}
                </button>
              ))}
              <button
                type="button"
                className="ps-util"
                onClick={() => {
                  setHudMode('compact');
                  setSelection('Cancel by Day 30 to avoid automatic 12-month renewal at $29/mo.');
                  setMood('scanning');
                  setTopic('Selected text');
                  setCaption('0-screenshot quick action ready.');
                }}
              >
                Ctrl+Shift+E
              </button>
            </>
          )}
        </div>
      </nav>

      {view === 'onboarding' || view === 'settings' ? (
        <div className={`v4-window-frame ${view === 'onboarding' ? 'is-wizard' : 'is-settings'}`}>
          <div className="v4-win-body">
            <SettingsWindow
              previewMode={view}
              previewSettings={settings}
              previewHasKey={view === 'settings'}
              previewGazeRef={gazeRef}
              onPreviewSettingsChange={setSettings}
              onPreviewComplete={(next) => {
                setSettings(next);
                setView('hud');
              }}
            />
          </div>
        </div>
      ) : (
        <div className="v4-hud-desktop" ref={desktopRef}>
          {/* Simulated open Windows application behind independent floating card windows */}
          <div className={`mock-win ${scenario.id === 'code' ? 'is-code' : ''}`}>
            <div className="mock-win-bar">
              <span className="mw-tab">
                <i className={`mw-badge b-${scenario.id}`}>{scenario.tabBadge}</i>
                {scenario.windowTitle}
              </span>
              <div className="mw-dots"><span /><span /><span /></div>
            </div>
            <div className="mock-win-body">
              {scenario.id === 'contract' && (
                <>
                  <small>SECTION 4.2 · RENEWAL &amp; BILLING TERMS</small>
                  <h3>Automatic Term Renewal</h3>
                  <p>
                    Unless written notice of non-renewal is delivered at least thirty (30) calendar days
                    prior to the anniversary date, this Agreement renews for successive twelve-month terms
                    at the prevailing Standard Tier rate of $29/mo billed annually.
                  </p>
                  <div className="mw-table">
                    <div><span>Monthly Starter</span><b>$12 / mo</b></div>
                    <div><span>Auto-Renew Standard</span><b data-annot-target="contract">$29 / mo</b></div>
                    <div><span>Cancellation Notice</span><b>30 days prior</b></div>
                  </div>
                </>
              )}
              {scenario.id === 'code' && (
                <>
                  <small>SRC / API / SYNC.TS · LINE 42</small>
                  <h3>syncWorkspaceFiles()</h3>
                  <pre className="mw-code">
                    {`40  export async function syncAll(items: File[]) {\n41    const results = [];\n`}
                    <span data-annot-target="code" style={{ display: 'inline-block' }}>
                      {`42    for (const file of items) {\n43      results.push(await uploadOne(file));\n44    }`}
                    </span>
                    {`\n45    return results;\n46  }`}
                  </pre>
                  <p className="mw-err">⚠ Latency spike: 2,410 ms for 20 sequential uploads</p>
                </>
              )}
              {scenario.id === 'budget' && (
                <>
                  <small>Q3_SAVINGS_MODEL.XLSX · SHEET 1</small>
                  <h3>Compound Deposit Plan</h3>
                  <div className="mw-table">
                    <div><span>Monthly Deposit (m)</span><b>$150</b></div>
                    <div><span>Expected Annual Return (r)</span><b data-annot-target="budget">8.0%</b></div>
                    <div><span>Horizon (y)</span><b>5 years</b></div>
                    <div><span>Total Contributed</span><b>$9,000</b></div>
                  </div>
                </>
              )}
              {scenario.id === 'mcp' && (
                <>
                  <small>ANTIGRAVITY · STDIO MCP SESSION</small>
                  <h3>Live Desktop Control via Koko</h3>
                  <pre className="mw-code">
                    {`> koko_screen_context({ include_image: false })\n  { active: "Q3_Savings_Model.xlsx", tokens: 42 }\n\n`}
                    <span data-annot-target="mcp" style={{ display: 'inline-block' }}>
                      {`> koko_annotate({ items: [{ kind: "arrow", x: 120, y: 410 }] })\n  { ok: true, drawn: 2 }`}
                    </span>
                    {`\n\n> koko_show_visual({ topic: "MCP Bridge Connected", cards: [...] })\n  { ok: true, cards: 2 }`}
                  </pre>
                </>
              )}
            </div>
          </div>

          <ScreenAnnotations items={liveAnnotations} batchId={batchId} avoidRects={avoidRects} />

          <VisualStage
            deck={{ ...scenario.deck, anchorRect: { x: 42, y: 74, w: 520, h: 375 } }}
            layout="right-stack"
            dockRect={{ x: Math.max(0, (window.innerWidth - dockW) * 0.5), y: window.innerHeight - dockH - 14, w: dockW, h: dockH }}
            onAction={(p) => {
              setTopic('Follow-up');
              setCaption(p);
              setMood('thinking');
              setMessages((prev) => [...prev, { id: `u-${Date.now()}`, role: 'user', text: p, ts: Date.now() }]);
            }}
            onFocusPoint={() => {}}
          />

          <div className="v4-preview-hud-dock">
            <HudWindow
              previewMood={mood}
              previewTopic={topic}
              previewCaption={caption}
              previewSelection={selection}
              previewMode={hudMode}
              previewMessages={messages}
              previewDeckCount={scenario.deck.cards.length}
              previewGazeRef={gazeRef}
              onPreviewModeChange={setHudMode}
              onPreviewAction={(action, value) => {
                if (action === 'settings') setView('settings');
                else if (action === 'live') {
                  setMood((m) => (m === 'listening' ? 'idle' : 'listening'));
                  setTopic((t) => (t === 'Listening' ? scenario.deck.topic : 'Listening'));
                  setCaption('Binary Live 1 · 115 Hz HPF + adaptive SNR barge-in.');
                } else if (action === 'lasso') {
                  setMood('scanning');
                  setTopic('Circle screen');
                  setCaption('Drag over any region in Windows (Ctrl+Shift+K).');
                } else if (action === 'close') {
                  setView('settings');
                } else if (action === 'ask' && value) {
                  setMood('happy');
                  setTopic('Answered');
                  const reply = `Here's the full breakdown for "${value}":\n- Koko automatically morphs taller whenever an answer exceeds 3 lines.\n- Scroll freely without losing a single word, or cut in anytime by voice or text.`;
                  setCaption(reply);
                  setMessages((prev) => [
                    ...prev,
                    { id: `u-${Date.now()}`, role: 'user', text: value, ts: Date.now() },
                    { id: `k-${Date.now() + 1}`, role: 'koko', text: reply, ts: Date.now() + 1 },
                  ]);
                  setHudMode('expanded');
                  setSelection(null);
                }
              }}
            />
          </div>
        </div>
      )}
    </div>
  );
}

export function App() {
  const [route, setRoute] = useState<WindowRoute>(getWindowRoute);

  useEffect(() => {
    document.documentElement.dataset.tauri = isTauri() ? 'true' : 'false';
    document.documentElement.dataset.route = getWindowRoute();
    const onHash = () => {
      const next = getWindowRoute();
      document.documentElement.dataset.route = next;
      setRoute(next);
    };
    window.addEventListener('hashchange', onHash);
    return () => window.removeEventListener('hashchange', onHash);
  }, []);

  const content = !isTauri()
    ? <BrowserPreviewShowcase />
    : (() => {
        switch (route) {
          case 'settings':
            return <SettingsWindow />;
          case 'card':
            return <CardWindow />;
          case 'lasso':
            return <LassoWindow />;
          case 'hud':
          default:
            return <HudWindow />;
        }
      })();

  return <ErrorBoundary>{content}</ErrorBoundary>;
}

export default App;
