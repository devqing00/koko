export interface QuickSelectionData {
  text: string;
  x: number;
  y: number;
}

interface QuickSelectionBarProps {
  data: QuickSelectionData | null;
  onAction: (actionLabel: string, prompt: string) => void;
  onDismiss: () => void;
}

const ACTIONS = [
  {
    id: 'explain',
    label: 'Explain',
    build: (t: string) => `Explain this highlighted excerpt clearly in 1-2 crisp visual cards:\n\n"${t}"`,
  },
  {
    id: 'summary',
    label: 'Summarize',
    build: (t: string) => `Summarize the key point and bottom-line impact of this text in 1 concise card:\n\n"${t}"`,
  },
  {
    id: 'math',
    label: 'Check Math',
    build: (t: string) => `Verify any numbers, rates, percentages, or math in this text with code execution:\n\n"${t}"`,
  },
  {
    id: 'simplify',
    label: 'Simplify',
    build: (t: string) => `Rewrite this in plain, zero-jargon everyday language:\n\n"${t}"`,
  },
] as const;

/**
 * Instant floating selection strip triggered by Ctrl+Shift+E.
 * Operates strictly on copied text (`skip_capture: true`) -> zero screenshot tokens!
 */
export function QuickSelectionBar({ data, onAction, onDismiss }: QuickSelectionBarProps) {
  if (!data) return null;

  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
  const barW = 328;
  const barH = data.text ? 82 : 48;
  const left = Math.max(14, Math.min(vw - barW - 14, data.x - barW * 0.5));
  const top = data.y > barH + 28 ? data.y - barH - 18 : Math.min(vh - barH - 16, data.y + 22);

  const preview = data.text.replace(/\s+/g, ' ').trim();

  return (
    <div
      className="quick-sel-bar"
      style={{ left, top, width: barW }}
      data-hit="true"
      role="dialog"
      aria-label="Quick selection actions"
    >
      <div className="qsb-top">
        <span className="qsb-badge">0 img tok</span>
        <span className="qsb-quote">
          {preview ? `“${preview.slice(0, 56)}${preview.length > 56 ? '…' : ''}”` : 'Highlight text first, then press Ctrl+Shift+E'}
        </span>
        <button type="button" className="qsb-close" onClick={onDismiss} aria-label="Dismiss selection bar">
          ×
        </button>
      </div>

      {preview && (
        <div className="qsb-chips">
          {ACTIONS.map((a) => (
            <button
              key={a.id}
              type="button"
              onClick={() => onAction(a.label, a.build(data.text))}
            >
              {a.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
