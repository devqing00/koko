export interface ActionBeaconData {
  id: number;
  kind: 'click' | 'type' | 'hotkey' | 'scroll' | 'focus' | 'open';
  x: number;
  y: number;
  label: string;
}

interface Props {
  beacon: ActionBeaconData | null;
}

/**
 * Crisp vermilion radar ring + floating action tag shown momentarily at the target screen coordinates
 * whenever Koko or MCP executes a live desktop action.
 */
export function ActionBeacon({ beacon }: Props) {
  if (!beacon) return null;
  return (
    <div
      key={beacon.id}
      className="action-beacon"
      style={{ left: beacon.x, top: beacon.y }}
      aria-hidden="true"
    >
      <span className="ab-ring" />
      <span className="ab-core" />
      <span className="ab-pill">
        <i className="ab-dot" />
        <b>{beacon.label}</b>
        <small>Esc</small>
      </span>
    </div>
  );
}
