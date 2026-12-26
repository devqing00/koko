import { useState } from 'react';
import { estimateQueriesForCredit, TIER_ESTIMATES, type AppSettings, type TokenLedger } from '../lib/schema';

export interface AgyStatus {
  installed: boolean;
  path: string | null;
  version: string | null;
  mcp_config_path: string;
  mcp_connected?: boolean;
  bundled_mcp_path?: string | null;
}

interface SettingsDrawerProps {
  open: boolean;
  settings: AppSettings;
  usage: TokenLedger;
  hasKey: boolean;
  agyStatus: AgyStatus | null;
  bridgeInfo: { port: number; url: string; token_path: string; token_preview: string } | null;
  onClose: () => void;
  onSaveSettings: (s: AppSettings) => void;
  onSaveKey: (k: string) => void;
  onConnectMcp: () => Promise<string>;
  onResetAgySession: () => Promise<void>;
  onClearMemory: () => void;
  onQuit?: () => void;
}

const VOICES = ['Kore', 'Puck', 'Charon', 'Aoede'] as const;

export function SettingsDrawer({
  open,
  settings,
  usage,
  hasKey,
  agyStatus,
  bridgeInfo,
  onClose,
  onSaveSettings,
  onSaveKey,
  onConnectMcp,
  onResetAgySession,
  onClearMemory,
  onQuit,
}: SettingsDrawerProps) {
  const [keyDraft, setKeyDraft] = useState('');
  const [copied, setCopied] = useState(false);
  const [mcpMsg, setMcpMsg] = useState<string | null>(null);
  const [connectingMcp, setConnectingMcp] = useState(false);
  const [resetDone, setResetDone] = useState(false);

  if (!open) return null;

  const runway = estimateQueriesForCredit(settings.credit_pool_usd || 80, settings.model_tier);
  const scriptPath = agyStatus?.bundled_mcp_path || 'C:\\koko\\koko-mcp.mjs';
  const mcpConfig = JSON.stringify(
    {
      mcpServers: {
        koko: {
          command: 'node',
          args: [scriptPath],
          env: {
            KOKO_BRIDGE_URL: bridgeInfo?.url || 'http://127.0.0.1:47821',
          },
        },
      },
    },
    null,
    2
  );

  const copyConfig = () => {
    navigator.clipboard?.writeText(mcpConfig).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    });
  };

  const handleOneClickMcp = async () => {
    setConnectingMcp(true);
    setMcpMsg(null);
    try {
      const msg = await onConnectMcp();
      setMcpMsg(msg);
    } catch (err) {
      setMcpMsg(String(err));
    } finally {
      setConnectingMcp(false);
    }
  };

  const handleResetSession = async () => {
    await onResetAgySession();
    setResetDone(true);
    setTimeout(() => setResetDone(false), 1800);
  };

  return (
    <div className="drawer-backdrop" onClick={onClose}>
      <aside
        className="settings-drawer"
        data-hit="true"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-label="Koko Settings"
      >
        <div className="drawer-head">
          <h2>Settings &amp; Token Budget</h2>
          <button type="button" className="cap-icon-btn" onClick={onClose} aria-label="Close settings">×</button>
        </div>

        {/* 1. AI Engine: Persistent Warm Antigravity Daemon vs Gemini API */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>AI Engine</strong>
            <span className={`status-dot ${agyStatus?.installed || hasKey ? 'is-ok' : ''}`}>
              {agyStatus?.installed
                ? `Warm agy daemon (${agyStatus.version || 'stream-json'})`
                : hasKey
                  ? 'Gemini API ready'
                  : 'Install agy or paste Gemini key'}
            </span>
          </div>
          <div className="tier-grid">
            {(
              [
                ['auto', 'Auto', 'Gemini key → agy'],
                ['antigravity', 'Antigravity', 'Warm agy quota'],
                ['gemini', 'Gemini API', 'Live 1 + API key'],
              ] as const
            ).map(([id, title, sub]) => (
              <button
                key={id}
                type="button"
                className={`tier-btn ${settings.ai_backend === id ? 'is-active' : ''}`}
                onClick={() => onSaveSettings({ ...settings, ai_backend: id })}
              >
                <strong>{title}</strong>
                <span>{sub}</span>
              </button>
            ))}
          </div>
          {agyStatus?.installed ? (
            <div className="sec-row">
              <span className="drawer-note">Persistent <code>stream-json</code> session keeps multi-turn memory warm in background.</span>
              <button type="button" className="btn-outline btn-compact" onClick={handleResetSession}>
                {resetDone ? 'Reset ✓' : 'New session'}
              </button>
            </div>
          ) : (
            <p className="drawer-note">
              No API key yet? Install Antigravity CLI in PowerShell (<code>irm https://antigravity.google/cli/install.ps1 | iex</code>), run <code>agy</code> to sign in with Google, and Koko runs on your Antigravity quota with warm sub-second streaming!
            </p>
          )}
        </section>

        {/* 2. Gemini API Key */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>Gemini API Key (Optional)</strong>
            <span className={`status-dot ${hasKey ? 'is-ok' : ''}`}>
              {hasKey ? 'Stored in Windows Credential Manager' : 'Optional if using Antigravity'}
            </span>
          </div>
          <div className="key-row">
            <input
              type="password"
              value={keyDraft}
              onChange={(e) => setKeyDraft(e.target.value)}
              placeholder="Paste AIza… key from Google AI Studio"
              aria-label="Gemini API Key"
            />
            <button
              type="button"
              className="btn-dark"
              onClick={() => {
                if (keyDraft.trim()) {
                  onSaveKey(keyDraft.trim());
                  setKeyDraft('');
                }
              }}
            >
              Save
            </button>
          </div>
        </section>

        {/* 3. Model Tier & $80 Runway */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>Model Tier (Smart Escalation)</strong>
            <span className="mono-accent">${settings.credit_pool_usd.toFixed(0)} ≈ {runway.toLocaleString()} queries</span>
          </div>
          <div className="tier-grid">
            {(['saver', 'balanced', 'deep'] as const).map((tier) => (
              <button
                key={tier}
                type="button"
                className={`tier-btn ${settings.model_tier === tier ? 'is-active' : ''}`}
                onClick={() => onSaveSettings({ ...settings, model_tier: tier })}
              >
                <strong>{TIER_ESTIMATES[tier].label}</strong>
                <span>${TIER_ESTIMATES[tier].inRate.toFixed(2)} / ${TIER_ESTIMATES[tier].outRate.toFixed(2)} per 1M</span>
              </button>
            ))}
          </div>
          <p className="drawer-note">
            Ultra-Saver routes everyday explanations to Gemini 3.5 Flash-Lite, and escalates to Gemini 3.8 Flash for Python math verification or direct screen actions.
          </p>
        </section>

        {/* 4. Live Voice & Direct Screen Actions */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>Live Voice &amp; Quick Selection</strong>
            <span className="mono-soft">L: Live · E: Selection</span>
          </div>
          <div className="voice-row">
            {VOICES.map((v) => (
              <button
                key={v}
                type="button"
                className={`voice-chip ${settings.voice_name === v ? 'is-active' : ''}`}
                onClick={() => onSaveSettings({ ...settings, voice_name: v })}
              >
                {v}
              </button>
            ))}
          </div>
          <label className="toggle-row">
            <span>
              Allow direct voice &amp; chat screen actions
              <small className="mono-soft">Lets Koko click, type, draw screen arrows, and open apps</small>
            </span>
            <input
              type="checkbox"
              checked={settings.allow_agent_actions}
              onChange={(e) => onSaveSettings({ ...settings, allow_agent_actions: e.target.checked })}
            />
          </label>
          <p className="drawer-note">
            Highlight text in any app and press <code>Ctrl+Shift+E</code> for instant 0-screenshot explanations. Drag the orb to the left/right screen edge to magnetically tuck it into the bezel.
          </p>
        </section>

        {/* 5. Live Token Ledger & Daily Hard Cap */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>Daily Spend Cap</strong>
            <span className="mono-accent">${usage.today_usd.toFixed(4)} / ${settings.daily_budget_usd.toFixed(2)}</span>
          </div>
          <input
            type="range"
            className="drawer-range"
            min={0.1}
            max={5.0}
            step={0.1}
            value={settings.daily_budget_usd}
            onChange={(e) => onSaveSettings({ ...settings, daily_budget_usd: Number(e.target.value) })}
          />
          <div className="usage-stats">
            <div><span>Calls today</span><b>{usage.calls_today}</b></div>
            <div><span>Cache hits (0 tok)</span><b>{usage.cache_hits}</b></div>
            <div><span>Skipped frames</span><b>{usage.skipped_unchanged_screens}</b></div>
            <div><span>Lifetime spend</span><b>${usage.lifetime_usd.toFixed(4)}</b></div>
          </div>
        </section>

        {/* 6. 1-Click MCP Bridge (Antigravity / Claude) */}
        <section className="drawer-sec">
          <div className="sec-row">
            <strong>MCP Server Bridge</strong>
            <span className={`status-dot ${agyStatus?.mcp_connected ? 'is-ok' : ''}`}>
              {agyStatus?.mcp_connected ? 'Connected in mcp_config.json ✓' : `127.0.0.1:${bridgeInfo?.port ?? 47821}`}
            </span>
          </div>

          <button
            type="button"
            className={`btn-mcp-connect ${agyStatus?.mcp_connected ? 'is-connected' : ''}`}
            onClick={handleOneClickMcp}
            disabled={connectingMcp}
          >
            {connectingMcp
              ? 'Connecting koko-mcp…'
              : agyStatus?.mcp_connected
                ? '✓ Re-sync koko-mcp to Antigravity'
                : 'Connect koko-mcp to Antigravity (1-Click)'}
          </button>
          {mcpMsg && <p className="mcp-feedback">{mcpMsg}</p>}

          <label className="toggle-row">
            <span>Allow Antigravity / Claude to read screen, annotate &amp; push visuals</span>
            <input
              type="checkbox"
              checked={settings.allow_mcp_control}
              onChange={(e) => onSaveSettings({ ...settings, allow_mcp_control: e.target.checked })}
            />
          </label>
          <label className="toggle-row">
            <span>
              Allow MCP mouse &amp; keyboard OS control
              <small className="warn-txt">Keep OFF unless actively automating Windows</small>
            </span>
            <input
              type="checkbox"
              checked={settings.allow_mcp_input}
              onChange={(e) => onSaveSettings({ ...settings, allow_mcp_input: e.target.checked })}
            />
          </label>
          <div className="mcp-snippet">
            <pre>{mcpConfig}</pre>
            <button type="button" className="btn-outline" onClick={copyConfig}>
              {copied ? 'Copied!' : 'Copy mcp_config.json'}
            </button>
          </div>
        </section>

        <div className="drawer-foot">
          <button type="button" className="btn-outline" onClick={onClearMemory}>
            Forget 24h local memory
          </button>
          {onQuit ? (
            <button type="button" className="btn-dark" onClick={onQuit}>
              Quit (Ctrl+Shift+Q)
            </button>
          ) : (
            <span className="mono-soft">K: Circle · E: Select · L: Live · Q: Quit</span>
          )}
        </div>
      </aside>
    </div>
  );
}
