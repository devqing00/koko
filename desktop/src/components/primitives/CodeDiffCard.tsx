import { useState } from 'react';
import type { CodeDiffCard } from '../../lib/schema';

interface Props {
  card: CodeDiffCard;
}

export function CodeDiffCardView({ card }: Props) {
  const [copied, setCopied] = useState(false);

  const copyAfter = () => {
    navigator.clipboard?.writeText(card.after).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div className="vk-diff">
      <div className="vk-diff-block is-before">
        {card.before.split('\n').map((line, i) => (
          <div key={i}><span className="vk-diff-sign">−</span>{line}</div>
        ))}
      </div>
      <div className="vk-diff-block is-after">
        {card.after.split('\n').map((line, i) => (
          <div key={i}><span className="vk-diff-sign">+</span>{line}</div>
        ))}
      </div>
      <div className="vk-diff-foot">
        <span>{card.note || ''}</span>
        <button type="button" className="vk-link-btn" onClick={copyAfter}>
          {copied ? 'Copied fix!' : 'Copy fix'}
        </button>
      </div>
    </div>
  );
}
