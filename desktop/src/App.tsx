import { useEffect, useRef, useState } from 'react';
import { SettingsWindow } from './windows/SettingsWindow';
import { HudWindow } from './windows/HudWindow';
import { CardWindow } from './windows/CardWindow';
import { LassoWindow } from './windows/LassoWindow';
import { VisualStage } from './components/VisualStage';
import { ScreenAnnotations, type ScreenAnnotation } from './components/ScreenAnnotations';
import { ErrorBoundary } from './components/ErrorBoundary';
import { DEMO_SCENARIOS, type DemoScenario } from './lib/demoDecks';
import { isTauri } from './lib/ipc';
import { DEFAULT_SETTINGS, type AppSettings, type EyeMood } from './lib/schema';

type WindowRoute = 'settings' | 'hud' | 'card' | 'lasso';
type PreviewView = 'onboarding' | 'settings' | 'hud';

const PREVIEW_ANNOTATIONS: Record<string, ScreenAnnotation[]> = {
  contract: [
    { kind: 'arrow', x: 530, y: 410, x2: 446, y2: 452, label: '+142% auto-jump' },
    { kind: 'pin', x: 472, y: 505, label: '30d opt-out' },
  ],
  code: [
    { kind: 'box', x: 50, y: 348, w: 330, h: 58 },
    { kind: 'pin', x: 472, y: 377, label: 'Serial await loop' },
    { kind: 'pin', x: 472, y: 450, label: '2,410 ms spike' },
  ],
  budget: [
    { kind: 'arrow', x: 530, y: 290, x2: 446, y2: 322, label: '8% APR' },
  ],
  mcp: [
    { kind: 'pin', x: 472, y: 274, label: '0-img inspect' },
    { kind: 'arrow', x: 530, y: 440, x2: 446, y2: 400, label: 'Live vector draw' },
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
  const [scenario, setScenario] = useState<DemoScenario>(DEMO_SCENARIOS[0]);
  const [settings, setSettings] = useState<AppSettings>({
    ...DEFAULT_SETTINGS,
    user_name: 'Tunde',
    onboarding_complete: false,
  });
  const [mood, setMood] = useState<EyeMood>('happy');
  const [topic, setTopic] = useState(DEMO_SCENARIOS[0].deck.topic);
  const [caption, setCaption] = useState(DEMO_SCENARIOS[0].deck.say);
  const [selection, setSelection] = useState<string | null>(null);
  const [batchId, setBatchId] = useState(1);
  const gazeRef = useRef<{ x: number; y: number } | null>(null);

  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      gazeRef.current = { x: e.clientX, y: e.clientY };
    };
    window.addEventListener('pointermove', onMove, { passive: true });
    return () => window.removeEventListener('pointermove', onMove);
  }, []);

  const selectScenario = (sc: DemoScenario) => {
    setScenario(sc);
    setTopic(sc.deck.topic);
    setCaption(sc.deck.say);
    setMood(sc.id === 'mcp' ? 'mcp' : 'happy');
    setSelection(null);
    setBatchId((b) => b + 1);
  };

  return (
    <div className="v4-preview-stage">
      {/* Compact top mode switcher for previewing all Koko v2.2 native surfaces */}
      <nav className="preview-switcher v4-switcher" aria-label="Koko v2.2 Preview">
        <span className="ps-brand">koko v2.2 · native</span>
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
        <div className="v4-hud-desktop">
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
                    <div><span>Auto-Renew Standard</span><b>$29 / mo</b></div>
                    <div><span>Cancellation Notice</span><b>30 days prior</b></div>
                  </div>
                </>
              )}
              {scenario.id === 'code' && (
                <>
                  <small>SRC / API / SYNC.TS · LINE 42</small>
                  <h3>syncWorkspaceFiles()</h3>
                  <pre className="mw-code">{`40  export async function syncAll(items: File[]) {
41    const results = [];
42    for (const file of items) {
43      results.push(await uploadOne(file));
44    }
45    return results;
46  }`}</pre>
                  <p className="mw-err">⚠ Latency spike: 2,410 ms for 20 sequential uploads</p>
                </>
              )}
              {scenario.id === 'budget' && (
                <>
                  <small>Q3_SAVINGS_MODEL.XLSX · SHEET 1</small>
                  <h3>Compound Deposit Plan</h3>
                  <div className="mw-table">
                    <div><span>Monthly Deposit (m)</span><b>$150</b></div>
                    <div><span>Expected Annual Return (r)</span><b>8.0%</b></div>
                    <div><span>Horizon (y)</span><b>5 years</b></div>
                    <div><span>Total Contributed</span><b>$9,000</b></div>
                  </div>
                </>
              )}
              {scenario.id === 'mcp' && (
                <>
                  <small>ANTIGRAVITY · STDIO MCP SESSION</small>
                  <h3>Live Desktop Control via Koko</h3>
                  <pre className="mw-code">{`> koko_screen_context({ include_image: false })
  { active: "Q3_Savings_Model.xlsx", tokens: 42 }

> koko_annotate({ items: [{ kind: "arrow", x: 120, y: 410 }] })
  { ok: true, drawn: 2 }

> koko_show_visual({ topic: "MCP Bridge Connected", cards: [...] })
  { ok: true, cards: 2 }`}</pre>
                </>
              )}
            </div>
          </div>

          <ScreenAnnotations items={PREVIEW_ANNOTATIONS[scenario.id] ?? []} batchId={batchId} />

          <VisualStage
            deck={{ ...scenario.deck, anchorRect: { x: 42, y: 74, w: 520, h: 340 } }}
            layout="right-stack"
            dockRect={{ x: Math.max(0, (window.innerWidth - 480) * 0.5), y: window.innerHeight - 140, w: 480, h: 124 }}
            onAction={(p) => {
              setTopic('Follow-up');
              setCaption(p);
              setMood('thinking');
            }}
            onFocusPoint={() => {}}
          />

          <div className="v4-preview-hud-dock">
            <HudWindow
              previewMood={mood}
              previewTopic={topic}
              previewCaption={caption}
              previewSelection={selection}
              previewGazeRef={gazeRef}
              onPreviewAction={(action, value) => {
                if (action === 'settings') setView('settings');
                else if (action === 'live') {
                  setMood((m) => (m === 'listening' ? 'idle' : 'listening'));
                  setTopic((t) => (t === 'Listening' ? scenario.deck.topic : 'Listening'));
                  setCaption('Binary Live 1 WebSocket · off-main-thread AudioWorklet.');
                } else if (action === 'lasso') {
                  setMood('scanning');
                  setTopic('Circle screen');
                  setCaption('Drag over any region in Windows (Ctrl+Shift+K).');
                } else if (action === 'close') {
                  setView('settings');
                } else if (action === 'ask' && value) {
                  setMood('happy');
                  setTopic('Answered');
                  setCaption(value.slice(0, 96));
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
    const onHash = () => setRoute(getWindowRoute());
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
