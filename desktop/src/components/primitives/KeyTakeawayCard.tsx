import type { TakeawayCard } from '../../lib/schema';

interface Props {
  card: TakeawayCard;
  onAction: (prompt: string) => void;
}

export function KeyTakeawayCard({ card, onAction }: Props) {
  return (
    <div className="vk-takeaway">
      <p className="vk-body">{card.body}</p>
      {card.accent && <div className="vk-accent-callout">{card.accent}</div>}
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
