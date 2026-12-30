import type { VisualDeck } from './schema';

export interface DemoScenario {
  id: 'contract' | 'code' | 'budget' | 'mcp';
  label: string;
  windowTitle: string;
  tabBadge: string;
  defaultPrompt: string;
  anchorRect: { x: number; y: number; w: number; h: number };
  deck: VisualDeck;
}

export const DEMO_SCENARIOS: DemoScenario[] = [
  {
    id: 'contract',
    label: 'Renewal Contract',
    windowTitle: 'Service_Renewal_2026.pdf',
    tabBadge: 'PDF',
    defaultPrompt: 'What is hidden in clause 4.2 and when is my cutoff?',
    anchorRect: { x: 54, y: 124, w: 496, h: 310 },
    deck: {
      id: 'demo-contract',
      topic: 'Auto-Renew Cutoff Trap',
      say: 'Cancel by Day 30—keep $12/mo, skip $29/mo.',
      checked_by_code: true,
      source: 'demo',
      anchorRect: { x: 54, y: 124, w: 496, h: 310 },
      cards: [
        {
          kind: 'takeaway',
          title: 'The catch',
          body: 'Silent auto-renewal locks you into 12 months at 2.4× the Starter rate unless written notice lands 30 days ahead.',
          accent: 'Cancel by Day 30',
        },
        {
          kind: 'diagram',
          variant: 'timeline',
          title: 'Renewal window',
          nodes: [
            { id: '1', label: 'Today', detail: 'Still on Starter at $12/mo. No cancellation fee.', value: 0 },
            { id: '2', label: 'Day 30 cutoff', detail: 'Final deadline to send written notice and keep the $12 rate.', value: 30, highlight: true },
            { id: '3', label: 'Auto-renew', detail: 'Billed $348 upfront ($29/mo × 12) automatically.', value: 60 },
          ],
        },
        {
          kind: 'table',
          title: '3-year cost check',
          columns: ['Plan', 'Monthly', '3-Year'],
          rows: [
            ['Auto-renew tier', '$29', '$1,044'],
            ['Lock Starter now', '$12', '$432'],
            ['Difference', '−$17', '−$612'],
          ],
          highlight_row: 1,
        },
      ],
    },
  },
  {
    id: 'code',
    label: 'server.ts Bug',
    windowTitle: 'src/api/sync.ts — VS Code',
    tabBadge: 'TS',
    defaultPrompt: 'Why is syncAll freezing for 2.4 seconds?',
    anchorRect: { x: 54, y: 124, w: 496, h: 268 },
    deck: {
      id: 'demo-code',
      topic: 'Sequential Await Loop',
      say: 'Run uploads concurrently: drops 2.4 s down to 180 ms.',
      checked_by_code: false,
      source: 'demo',
      anchorRect: { x: 54, y: 124, w: 496, h: 268 },
      cards: [
        {
          kind: 'code_diff',
          title: 'Batch uploads safely',
          lang: 'ts',
          before: `for (const file of items) {\n  results.push(await uploadOne(file));\n}`,
          after: `const results = await Promise.all(\n  items.map((file) => uploadOne(file))\n);`,
          note: 'Use a concurrency limiter if items.length can exceed 20.',
        },
        {
          kind: 'diagram',
          variant: 'bars',
          title: 'Measured latency',
          nodes: [
            { id: '1', label: 'Sequential loop', value: 2410, detail: '20 × ~120 ms waits stacked end-to-end.' },
            { id: '2', label: 'Promise.all()', value: 180, detail: 'All 20 uploads run in parallel over HTTP/2.', highlight: true },
          ],
        },
      ],
    },
  },
  {
    id: 'budget',
    label: 'Budget / What-If',
    windowTitle: 'Q3_Savings_Model.xlsx',
    tabBadge: 'XLS',
    defaultPrompt: 'Model compound growth with sliders and verify by code',
    anchorRect: { x: 54, y: 124, w: 496, h: 266 },
    deck: {
      id: 'demo-budget',
      topic: 'Savings & Rate Explorer',
      say: 'Drag sliders below—recomputes locally at zero tokens.',
      checked_by_code: true,
      source: 'demo',
      anchorRect: { x: 54, y: 124, w: 496, h: 266 },
      cards: [
        {
          kind: 'formula',
          title: 'Live compound curve',
          expression: 'm * 12 * ((1 + r / 100)^y - 1) / (r / 100)',
          display: 'FV = 12m · ((1 + r)ʸ − 1) / r',
          unit: '$',
          vars: [
            { name: 'm', label: 'Monthly deposit', min: 25, max: 500, step: 25, default: 150, unit: '$' },
            { name: 'r', label: 'Annual rate', min: 1, max: 18, step: 0.5, default: 8, unit: '%' },
            { name: 'y', label: 'Years', min: 1, max: 20, step: 1, default: 5, unit: 'yr' },
          ],
          note: 'Zero tokens used as you drag — computed locally with safe math parsing.',
        },
        {
          kind: 'diagram',
          variant: 'graph',
          title: 'Zero-waste pipeline',
          nodes: [
            { id: '1', label: 'dHash check', detail: 'Skips unchanged screens instantly (0 tokens).' },
            { id: '2', label: 'Flash-Lite', detail: '$0.30 / 1M input handles everyday asks.', highlight: true },
            { id: '3', label: 'Local Brain', detail: 'On-device brain.json learns apps & preferences.' },
            { id: '4', label: 'Local sliders', detail: 'Infinite live what-if tweaks at zero cost.' },
          ],
        },
      ],
    },
  },
  {
    id: 'mcp',
    label: 'MCP · Antigravity',
    windowTitle: 'Antigravity MCP Live Control',
    tabBadge: 'MCP',
    defaultPrompt: 'Simulate Antigravity driving Koko via localhost MCP bridge',
    anchorRect: { x: 54, y: 124, w: 496, h: 260 },
    deck: {
      id: 'demo-mcp',
      topic: 'MCP Bridge Connected',
      say: 'Metadata first, dHash skips dupes, live cards on screen.',
      checked_by_code: true,
      source: 'mcp',
      anchorRect: { x: 54, y: 124, w: 496, h: 260 },
      cards: [
        {
          kind: 'diagram',
          variant: 'graph',
          title: 'Antigravity → Koko',
          nodes: [
            { id: '1', label: 'MCP Stdio', detail: '8 ultra-lean tools (<1,000 schema tokens total).' },
            { id: '2', label: 'UIA + CLI', detail: 'Grounded Windows control + hidden PowerShell.', highlight: true },
            { id: '3', label: 'SVG Overlay', detail: 'Curved SVG callouts, text notes, and corner cards.' },
          ],
        },
        {
          kind: 'table',
          title: 'Token diet vs naive MCP',
          columns: ['Operation', 'Naive', 'Koko MCP'],
          rows: [
            ['Tool schema load', '~4,800 tok', '<1,000 tok'],
            ['Same screen poll', '~1,290 tok', '0 tok (dHash)'],
            ['Active window check', '~1,290 tok', '~45 tok'],
          ],
          highlight_row: 1,
        },
      ],
    },
  },
];
