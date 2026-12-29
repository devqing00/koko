import type { TakeawayCard } from '../../lib/schema';

interface Props {
  card: TakeawayCard;
  onAction: (prompt: string) => void;
}

export function KeyTakeawayCard({ card, onAction }: Props) {
  const lines = (card.body || '')
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);
  const hasBullets = lines.some((l) => /^[•\-*]\s+/.test(l));

  return (
    <div className="vk-takeaway">
      {card.accent && <div className="vk-accent-callout">{card.accent}</div>}
      {hasBullets ? (
        <ul className="vk-bullets">
          {lines.map((line, i) => (
            <li key={i}>{line.replace(/^[•\-*]\s+/, '')}</li>
          ))}
        </ul>
      ) : lines.length > 1 ? (
        <div className="vk-body-stack">
          {lines.map((line, i) => (
            <p key={i} className="vk-body">{line}</p>
          ))}
        </div>
      ) : (
        <p className="vk-body">{card.body}</p>
      )}
      <div className="vk-chips">
        <button type="button" onClick={() => onAction(`Explain "${card.title}" even more simply in 2 sentences`)}>
          Simpler
        </button>
        <button type="button" onClick={() => onAction(`Verify the numbers in "${card.title}" with Python code`)}>
          Check with code
        </button>
        <button type="button" onClick={() => onAction(`Turn "${card.title}" into a crisp visual diagram`)}>
          Diagram
        </button>
      </div>
    </div>
  );
}
