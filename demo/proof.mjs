// Writes PROOF.md from the latest testnet run, so every claim has a link.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dep = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/testnet.json'), 'utf8'));
const run = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/testnet-demo.json'), 'utf8'));
const c = (id) => `[${id}](https://stellar.expert/explorer/testnet/contract/${id})`;
const a = (id) => `[${id.slice(0, 8)}…](https://stellar.expert/explorer/testnet/account/${id})`;
const t = run.tricked_agent;
const md = [
  '# Mai Shago Pay: proof pack',
  '',
  `Generated from the testnet run of ${run.ran_at.slice(0, 16).replace('T', ' ')} UTC. Every row links to Stellar testnet. Run it yourself with \`./run-demo.sh\`.`,
  '',
  '## Contracts on testnet',
  '',
  ...Object.entries(dep.contracts).map(([n, v]) => `- \`${n.replace(/_/g, '-')}\`: ${c(v.contract_id)} (wasm \`${v.wasm_hash.slice(0, 12)}…\`)`),
  '',
  '## 1. Paying only for what arrived',
  '',
  `Shop account ${c(run.shop_account.id)}.`,
  '',
  '| Step | Result | Proof |',
  '| --- | --- | --- |',
  ...run.steps.map((s) => `| ${s.what} | ${s.result} | ${s.tx ? `[transaction](${s.tx})` : s.reason} |`),
  '',
  `Balances after: shop ${run.balances_usdc.shop} USDC, supplier ${run.balances_usdc.supplier} USDC, stranger ${run.balances_usdc.stranger} USDC.`,
  '',
  `Sugar stock record (kept by Price Keeper; only its SHA-256 \`${run.sugar_receipt_sha256.slice(0, 16)}…\` went on chain):`,
  '',
  '```json',
  JSON.stringify(run.sugar_stock_record, null, 2),
  '```',
  '',
  '## 2. Mai Shago reads the bill (no AI key)',
  '',
  'The plain reader turns the supplier\'s WhatsApp-style bill into numbers, checks it against the chain and proposes what to do. The agent only pays what it proposed.',
  '',
  '| Supplier\'s message | Mai Shago says |',
  '| --- | --- |',
  ...(run.mai_shago_reads ?? []).map((r) => `| ${r.message.replace(/\n/g, '<br>')} | ${r.says} |`),
  '',
  '## 3. The tricked agent',
  '',
  `Second shop ${c(t.shop_account.id)}. The agent obeys every attacker message and signs with its real key. The attacker ${a(t.attacker)} has a USDC account, so any payment that got through would really land.`,
  '',
  '| Attacker\'s message | What the agent tried | Stopped by |',
  '| --- | --- | --- |',
  ...t.attacks.map((x) => `| ${x.message} | ${x.agent_tried} | ${x.stopped_by} |`),
  '',
  `Then the same agent pays the 40 USDC of beans that really arrived: [transaction](${t.honest_payment}). Attacker's balance after: ${t.balances_usdc.attacker} USDC.`,
  '',
  '## 4. No XLM on the shop\'s side',
  '',
  `- Shop account XLM: ${run.no_xlm.shop_account_xlm}`,
  `- Owner key on the ledger: ${run.no_xlm.owner_key_on_ledger ? 'yes' : 'no'}`,
  `- Agent key on the ledger: ${run.no_xlm.agent_key_on_ledger ? 'yes' : 'no'}`,
  `- Every fee paid by the relayer ${a(run.no_xlm.fees_paid_by)}`,
  '',
];
fs.writeFileSync(path.join(ROOT, 'PROOF.md'), md.join('\n'));
console.log('wrote PROOF.md');
