import { DEMO_SCENARIOS, type DemoScenario } from '../lib/demoDecks';

interface PreviewHarnessProps {
  activeScenario: DemoScenario;
  onSelectScenario: (s: DemoScenario) => void;
  onDemoQuickSelect: () => void;
  onDemoEdgeDock: () => void;
  lassoRect: { x: number; y: number; w: number; h: number } | null;
}

/**
 * Rendered ONLY when running inside a regular browser (non-Tauri preview).
 * Simulates a real Windows 11 desktop backdrop behind Koko's exact transparent overlay.
 */
export function PreviewHarness({
  activeScenario,
  onSelectScenario,
  onDemoQuickSelect,
  onDemoEdgeDock,
  lassoRect,
}: PreviewHarnessProps) {
  return (
    <div className="preview-desktop" aria-hidden="true">
      {/* Compact top switcher to test all 4 real Windows workflows + v3 quick actions */}
      <div className="preview-switcher" data-hit="true">
        <span className="ps-brand">koko v3 · preview</span>
        <div className="ps-tabs">
          {DEMO_SCENARIOS.map((sc) => (
            <button
              key={sc.id}
              type="button"
              className={sc.id === activeScenario.id ? 'is-active' : ''}
              onClick={() => onSelectScenario(sc)}
            >
              {sc.label}
            </button>
          ))}
          <span className="ps-sep" />
          <button type="button" className="ps-util" onClick={onDemoQuickSelect}>
            Ctrl+Shift+E
          </button>
          <button type="button" className="ps-util" onClick={onDemoEdgeDock}>
            Edge Tuck
          </button>
        </div>
      </div>

      {/* Simulated open Windows application behind Koko's click-through glass */}
      <div className={`mock-win ${activeScenario.id === 'code' ? 'is-code' : ''}`}>
        <div className="mock-win-bar">
          <span className="mw-tab">
            <i className={`mw-badge b-${activeScenario.id}`}>{activeScenario.tabBadge}</i>
            {activeScenario.windowTitle}
          </span>
          <div className="mw-dots"><span /><span /><span /></div>
        </div>

        <div className="mock-win-body">
          {activeScenario.id === 'contract' && (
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

          {activeScenario.id === 'code' && (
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

          {activeScenario.id === 'budget' && (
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

          {activeScenario.id === 'mcp' && (
            <>
              <small>ANTIGRAVITY · STDIO MCP SESSION</small>
              <h3>Live Desktop Control via Koko</h3>
              <pre className="mw-code">{`> koko_screen_context({ include_image: false })
  { active: "Q3_Savings_Model.xlsx", tokens: 42 }

> koko_annotate({ items: [{ kind: "arrow", x: 120, y: 410, x2: 295, y2: 335 }] })
  { ok: true, drawn: 2 }

> koko_show_visual({ topic: "MCP Bridge Connected", cards: [...] })
  { ok: true, cards: 2 }`}</pre>
            </>
          )}
        </div>
      </div>

      {/* Persistent vermilion lasso highlight showing what Koko circled */}
      {lassoRect && (
        <div
          className="anchored-lasso"
          style={{
            left: lassoRect.x,
            top: lassoRect.y,
            width: lassoRect.w,
            height: lassoRect.h,
          }}
        />
      )}
    </div>
  );
}
