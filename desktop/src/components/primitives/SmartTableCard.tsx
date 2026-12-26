import { useState } from 'react';
import type { TableCard } from '../../lib/schema';

interface Props {
  card: TableCard;
}

export function SmartTableCard({ card }: Props) {
  const [sortCol, setSortCol] = useState<number | null>(null);
  const [asc, setAsc] = useState(true);
  const [copied, setCopied] = useState(false);

  const sortedRows = [...card.rows];
  if (sortCol !== null) {
    sortedRows.sort((a, b) => {
      const av = String(a[sortCol] ?? '');
      const bv = String(b[sortCol] ?? '');
      const an = Number(av.replace(/[^0-9.-]/g, ''));
      const bn = Number(bv.replace(/[^0-9.-]/g, ''));
      const cmp = !Number.isNaN(an) && !Number.isNaN(bn) && av.match(/[0-9]/) && bv.match(/[0-9]/)
        ? an - bn
        : av.localeCompare(bv);
      return asc ? cmp : -cmp;
    });
  }

  const toggleSort = (idx: number) => {
    if (sortCol === idx) {
      setAsc(!asc);
    } else {
      setSortCol(idx);
      setAsc(true);
    }
  };

  const copyMd = () => {
    const header = `| ${card.columns.join(' | ')} |`;
    const sep = `| ${card.columns.map(() => '---').join(' | ')} |`;
    const body = card.rows.map((r) => `| ${r.join(' | ')} |`).join('\n');
    navigator.clipboard?.writeText(`${header}\n${sep}\n${body}`).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div className="vk-table-wrap">
      <table className="vk-table">
        <thead>
          <tr>
            {card.columns.slice(0, 4).map((col, idx) => (
              <th key={col + idx} onClick={() => toggleSort(idx)} title="Click to sort">
                {col}
                {sortCol === idx ? (asc ? ' ↑' : ' ↓') : ''}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {sortedRows.map((row, ri) => (
            <tr key={ri} className={card.highlight_row === ri ? 'is-hot' : ''}>
              {row.slice(0, 4).map((cell, ci) => (
                <td key={ci}>{cell}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      <div className="vk-table-foot">
        <button type="button" className="vk-link-btn" onClick={copyMd}>
          {copied ? 'Copied Markdown' : 'Copy table'}
        </button>
      </div>
    </div>
  );
}
