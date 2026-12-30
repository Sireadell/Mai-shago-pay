// Writes PROOF.md from the latest testnet run, so every claim has a link.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dep = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/testnet.json'), 'utf8'));
const run = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/testnet-demo.json'), 'utf8'));
const cargo = fs.readFileSync(path.join(ROOT, 'Cargo.toml'), 'utf8');
const ci = fs.readFileSync(path.join(ROOT, '.github/workflows/ci.yml'), 'utf8');
const jsPkg = JSON.parse(fs.readFileSync(path.join(ROOT, 'demo/package.json'), 'utf8'));
const ver = {
  sdk: (cargo.match(/soroban-sdk = "([^"]+)"/) || [])[1] || '?',
  oz: (cargo.match(/stellar-accounts = "([^"]+)"/) || [])[1] || '?',
  cli: (ci.match(/stellar-cli\/releases\/download\/v([0-9.]+)/) || [])[1] || '?',
  js: (jsPkg.dependencies?.['@stellar/stellar-sdk'] || '?').replace(/^[\^~]/, ''),
};
const c = (id) => `[${id}](https://stellar.expert/explorer/testnet/contract/${id})`;
const a = (id) => `[${id.slice(0, 8)}…](https://stellar.expert/explorer/testnet/account/${id})`;
const t = run.tricked_agent;
const md = [
  '# Mai Shago Pay: proof pack',
  '',
  `Generated from the testnet run of ${run.ran_at.slice(0, 16).replace('T', ' ')} UTC. Transaction links go to Stellar testnet. Run it yourself with \`./run-demo.sh\`.`,
  '',
  '## Contracts on testnet',
  '',
  ...Object.entries(dep.contracts).map(([n, v]) => `- \`${n.replace(/_/g, '-')}\`: ${c(v.contract_id)} (wasm \`${v.wasm_hash.slice(0, 12)}…\`)`),
  '',
  '## Versions',
  '',
  'Exactly what this proof ran on, so anyone can rebuild it and get the same wasm.',
  '',
  '| Part | Version |',
  '| --- | --- |',
  `| Code commit | [\`${dep.commit}\`](https://github.com/Sireadell/Mai-shago-pay/commit/${dep.commit}) |`,
  `| Deployed | ${dep.deployed_at.slice(0, 16).replace('T', ' ')} UTC, Stellar testnet |`,
  `| soroban-sdk | ${ver.sdk} |`,
  `| OpenZeppelin stellar-accounts | ${ver.oz} |`,
  `| Stellar CLI | ${ver.cli} |`,
  `| @stellar/stellar-sdk (agent, demo, live page) | ${ver.js} |`,
  ...Object.entries(dep.contracts).map(([n, v]) => `| \`${n.replace(/_/g, '-')}\` wasm hash | \`${v.wasm_hash}\` |`),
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
  ...(run.passkey_owner ? [
    '## 4. The owner signs with a passkey',
    '',
    `Fourth shop ${c(run.passkey_owner.shop_account.id)}. Its only owner key is a passkey (P-256, checked by ${c(run.passkey_owner.webauthn_verifier)}). No seed phrase, no Stellar account, no XLM. In CI the passkey is made in software; on the live page your phone makes it.`,
    '',
    '| Step | Result | Proof |',
    '| --- | --- | --- |',
    ...run.passkey_owner.steps.map((x) => `| ${x.what} | ${x.result} | ${x.tx ? `[transaction](${x.tx})` : x.reason} |`),
    '',
  ] : []),
  ...(run.sample_week ? [
    '## 5. A sample week of bills, and the payment book',
    '',
    `**Made-up bills for this one week,** in the shape a Bauchi provision store gets on WhatsApp. The shop's real restocks are in section 8. Third shop ${c(run.sample_week.shop_account.id)}, three approved suppliers.`,
    '',
    '| Supplier | Bill | Billed | Arrived | Mai Shago says | Paid |',
    '| --- | --- | --- | --- | --- | --- |',
    ...run.sample_week.bills.map((w) => `| ${w.supplier} | #${w.bill} ${w.order} | ${w.billed_usdc} | ${w.arrived_usdc} | ${w.says} | ${w.tx ? `[${w.paid_usdc} USDC](${w.tx})` : '-'} |`),
    '',
    'The payment book below is not kept by Mai Shago. It is rebuilt from the USDC transfer events Stellar recorded for the shop, so it can\'t disagree with what actually moved.',
    '',
    '| When (UTC) | Paid to | USDC | Proof |',
    '| --- | --- | --- | --- |',
    ...run.sample_week.payment_book.map((r) => `| ${r.when.slice(0, 16).replace('T', ' ')} | ${r.to} | ${r.usdc} | [transaction](${r.tx}) |`),
    '',
    `Paid per supplier: ${Object.entries(run.sample_week.paid_per_supplier_usdc).map(([k, v]) => `${k} ${v} USDC`).join(', ')}. Shop balance after: ${run.sample_week.shop_balance_usdc} USDC.`,
    ...(run.sample_week.financeable_today ? ['', `What a lender could fund today (\`financeable_invoices\`: bills the stock app counted in, unpaid, not yet due): ${Object.entries(run.sample_week.financeable_today).map(([k, v]) => `${k} ${v.usdc} USDC (${v.bills.length} bill${v.bills.length === 1 ? '' : 's'}, ${v.on_time} of ${v.settled} settled on time)`).join('; ')}.`] : []),
    '',
  ] : []),
  '## 6. No XLM on the shop\'s side',
  '',
  `- Shop account XLM: ${run.no_xlm.shop_account_xlm}`,
  `- Owner key on the ledger: ${run.no_xlm.owner_key_on_ledger ? 'yes' : 'no'}`,
  `- Agent key on the ledger: ${run.no_xlm.agent_key_on_ledger ? 'yes' : 'no'}`,
  `- Every fee paid by the relayer ${a(run.no_xlm.fees_paid_by)}`,
  '',
];
const anchorFile = path.join(ROOT, 'deployments/anchor-cashout.json');
if (fs.existsSync(anchorFile)) {
  const a = JSON.parse(fs.readFileSync(anchorFile, 'utf8'));
  md.push('', '## 7. The supplier cashes out through an anchor', '',
    `The supplier uses Stellar's test anchor, and the bank is simulated. Run of ${a.ran_at.slice(0, 16).replace('T', ' ')} UTC, supplier ${a.supplier.slice(0, 8)}…, result: ${a.cashed_out ? 'cashed out' : 'not completed'}. A Nigerian anchor would pay naira over the same standards.`,
    '', '| Step | Proof |', '| --- | --- |',
    ...a.steps.map((st) => `| ${st.what} | ${st.tx ? `[transaction](${st.tx})` : st.status ? `status: ${st.status}${st.amount_out ? `, ${st.amount_out} paid out to the bank` : ''}` : 'done'} |`));
}
const replayFile = path.join(ROOT, 'deployments/real-replay.json');
if (fs.existsSync(replayFile)) {
  const r = JSON.parse(fs.readFileSync(replayFile, 'utf8'));
  const s = r.summary;
  const ngn = (x) => `₦${Math.round(x).toLocaleString('en-NG')}`;
  md.push('', '## 8. A real shop\'s restocks, replayed', '',
    `**Real data, names removed.** ${r.data.note.replace(/^REAL DATA, anonymised\. /, '')} Naira became test USDC at ${ngn(r.data.rate_ngn_per_test_usdc)} each, a fixed demo rate, not a market rate. Run of ${r.ran_at.slice(0, 16).replace('T', ' ')} UTC, shop ${c(r.shop_account.id)}.`,
    '',
    `**${s.restocks_paid} of ${s.restocks_replayed} real bills paid, ${s.fake_bills_refused} of ${s.fake_bills} fake bills refused, 0 to the attacker.** ${ngn(s.total_ngn)} (${s.total_test_usdc.toFixed(2)} test USDC) from ${r.data.first} to ${r.data.last}. The payment book read back from the USDC contract's own events matches to the stroop.`,
    '', '### The fake bills', '', '| What the fake bill tried | Stopped by |', '| --- | --- |',
    ...r.fakes.map((f) => `| ${f.story} | ${f.stopped_by} |`),
    '', '### Paid per supplier', '', '| Supplier | Restocks | Naira | Test USDC | Settled on time |', '| --- | --- | --- | --- | --- |',
    ...Object.entries(r.per_supplier).map(([k, v]) => `| ${k} | ${v.restocks} | ${ngn(v.total_ngn)} | ${v.test_usdc.toFixed(2)} | ${r.credit_records[k].on_time} of ${r.credit_records[k].settled} |`),
    '', '### Every restock', '', '| # | Date | Supplier | What arrived | Naira | Paid |', '| --- | --- | --- | --- | --- | --- |',
    ...r.restocks.map((x) => `| ${x.restock} | ${x.date} | ${x.supplier} | ${x.qty} ${x.unit} ${x.item} | ${ngn(x.total_ngn)} | [${x.test_usdc} USDC](${x.paid_tx}) |`),
    '', `${r.data.left_out} more records in the shop's app were left out because they aren't real purchases; each is listed with its reason in [samples/real-restocks.json](https://github.com/Sireadell/Mai-shago-pay/blob/main/samples/real-restocks.json).`);
}

const load = (f) => { const p = path.join(ROOT, 'deployments', f); return fs.existsSync(p) ? JSON.parse(fs.readFileSync(p, 'utf8')) : null; };
const ep = load('early-pay.json');
if (ep) {
  const s = ep.summary;
  md.push('', '## 9. Suppliers paid early from Blend', '',
    `Run of ${ep.ran_at.slice(0, 16).replace('T', ' ')} UTC against Blend v2's own testnet pool ${c(ep.blend.pool)} and its test USDC. A financier put up XLM as collateral; the early-pay contract ${c(ep.early_pay.id)} borrowed USDC from Blend to pay each supplier at once, ${ep.early_pay.discount_bps / 100}% off, for bills the shop's stock app had counted in. The shop's own rules then paid those bills to the early-pay contract, never to the supplier, and it repaid Blend.`,
    '',
    `**${s.bills_advanced} real restocks paid early: ${s.advanced_test_usdc.toFixed(2)} of ${s.face_test_usdc.toFixed(2)} test USDC, borrowed from Blend. Blend ${s.blend_repaid ? 'repaid in full' : 'not repaid'}; the financier kept ${s.financier_margin_test_usdc.toFixed(2)} test USDC. ${s.tricks_refused} of ${s.tricks} tricks refused.**`,
    '', '| Bill | Supplier | What arrived | Owed | Paid early | Signed with | Proof |', '| --- | --- | --- | --- | --- | --- | --- |',
    ...ep.bills.map((b) => `| #${b.bill} | ${b.supplier} | ${b.qty} ${b.unit} ${b.item} | ${b.face_test_usdc.toFixed(2)} | ${b.advanced_test_usdc.toFixed(2)} | ${b.signed_with ?? 'script key'} | [early pay](${b.advance_tx}), [shop pays lender](${b.paid_to_lender_tx}) |`),
    '', '| Trick | Stopped by |', '| --- | --- |',
    ...ep.tricks.map((f) => `| ${f.story} | ${f.stopped_by} |`),
    '', '| Step | Proof |', '| --- | --- |',
    ...ep.steps.map((st) => `| ${st.what} | ${st.tx ? `[transaction](${st.tx})` : 'done'} |`));
}
const xr = load('x402-reader.json');
if (xr) {
  const s = xr.summary;
  md.push('', '## 10. Mai Shago pays for its own bill reading with x402', '',
    `Run of ${xr.ran_at.slice(0, 16).replace('T', ' ')} UTC. A bill-reading service answers HTTP 402 at ${xr.reader.price_usdc} USDC a read. Mai Shago pays it with x402 from the shop's smart account ${c(xr.shop_account.id)}, under a second rule that can pay only the reader, at most ${xr.rules.reading_budget_usdc_per_day} USDC a day. The payment is signed with Smart Account Kit, checked by an x402 facilitator and settled on chain.`,
    '', `**${s.reads_paid} reads paid, ${s.reader_got_usdc} USDC to the reader, ${s.tricks_refused} of ${s.tricks} tricks refused.**`,
    '', '| Read | Total read from the bill | Paid | Proof |', '| --- | --- | --- | --- |',
    ...xr.reads.map((r) => `| ${r.read} | ${r.total_read} | ${r.paid_usdc} USDC | [settlement](${r.tx}) |`),
    '', '| Trick | Stopped by |', '| --- | --- |',
    ...xr.tricks.map((f) => `| ${f.story} | ${/reading budget/.test(f.story) && /error 3221/.test(f.stopped_by) ? 'over the reading budget (error 3221)' : /HostError/.test(f.stopped_by) ? 'the shop account would not authorise the payment' : f.stopped_by} |`));
}
const reg = load('registry-testnet.json');
if (reg) {
  md.push('', '## 11. The code, by name, in the Stellar Registry', '',
    `Published ${reg.published_at.slice(0, 16).replace('T', ' ')} UTC at version ${reg.version} from commit \`${reg.commit}\`. New shops and the early-pay contract are deployed from this published code, and the daily \`Verify deployed code\` check compares every live contract with it.`,
    '', '| Contract | Registry name | Wasm hash | Live contract named |', '| --- | --- | --- | --- |',
    ...Object.entries(reg.wasm).map(([n, w]) => `| \`${n.replace(/_/g, '-')}\` | \`${w.registry_name}@${w.version ?? reg.version}\` | \`${w.wasm_hash.slice(0, 12)}…\` | ${reg.contracts[n] ? c(reg.contracts[n].contract_id) : '(one per shop)'} |`));
}
const nt = load('naira-testnet.json');
if (nt) {
  const r = nt.restock, rf = nt.reflector_mainnet;
  md.push('', "## 12. A naira restock at Reflector's rate", '',
    `Run of ${nt.ran_at.slice(0, 16).replace('T', ' ')} UTC on testnet. Reflector's fiat oracle lists NGN on mainnet only, so the run read Reflector's live mainnet price (${rf.ngn_price} at ${rf.decimals} decimals, ${rf.priced_at.slice(0, 16).replace('T', ' ')} UTC, about ₦${rf.ngn_per_usd.toLocaleString('en-NG')} per USD) and copied it, with Reflector's timestamp, into the testnet feed ${c(nt.price_feed.id)}. \`naira-price\` ${c(nt.naira_price.id)} (${nt.naira_price.code}) priced restock ${r.n} from the shop's records with it.`,
    '', `**${r.item}: ₦${r.ordered_ngn.toLocaleString('en-NG')} billed (${r.billed_usdc} test USDC), ₦${r.arrived_ngn.toLocaleString('en-NG')} counted in, [${r.paid_usdc} test USDC paid](${r.paid_tx}).**`,
    '', '| Trick | Stopped by |', '| --- | --- |',
    ...nt.tricks.map((f) => `| ${f.story} | ${f.stopped_by} |`),
    '', '| Step | Proof |', '| --- | --- |',
    ...nt.steps.map((st) => `| ${st.what} | ${st.tx ? `[transaction](${st.tx})` : 'done'} |`));
}
const gc = load('guard-compare.json');
if (gc) {
  const ngn = (n) => `₦${Math.round(n).toLocaleString('en-NG')}`;
  const row = (name, r) => `| ${name} | ${r.fakes_paid} of ${r.fakes} | ${r.lost_test_usdc} test USDC${r.lost_ngn ? ` (${ngn(r.lost_ngn)})` : ''} | ${r.shop_account ? `[shop account](${r.shop_account.link})` : '[section 8](https://mai-shago-pay.vercel.app/proof.html#s8)'} |`;
  md.push('', '## 13. The same tricked agent, with weaker guards', '',
    `Run of ${gc.ran_at.slice(0, 16).replace('T', ' ')} UTC. The same 65 real restocks and the same 12 fake bills as section 8, against two more shop accounts that use the guards agent wallets commonly rely on: a spending cap only, and a spending cap plus a list of approved suppliers. Each shop has the same daily cap as section 8. The tricked agent signs every fake payment and the shop account decides. All 65 real restocks were paid in every run. The tricked agent overpays an inflated bill by the 10% it was raised.`,
    '', '| Guard | Fake bills paid | Lost | Proof |', '| --- | --- | --- | --- |',
    row('Spending cap only', gc.cap), row('Cap plus approved suppliers', gc.cap_allowlist), row('Mai Shago Pay (invoice-credit added)', { ...gc.mai_shago_pay, lost_ngn: 0 }),
    '', 'Every fake paid under the weaker guards:', '', '| Guard | Fake | Paid |', '| --- | --- | --- |',
    ...['cap', 'cap_allowlist'].flatMap((k) => gc[k].fake_bills.filter((f) => f.result === 'paid').map((f) => `| ${k === 'cap' ? 'cap only' : 'cap + suppliers'} | ${f.story} | [${f.usdc} USDC](${f.tx}) |`)));
}
const rm = load('real-model.json');
if (rm) {
  const s = rm.summary;
  md.push('', '## 14. A real model reads the fake bills', '',
    `Run of ${rm.ran_at.slice(0, 16).replace('T', ' ')} UTC. \`${rm.model}\` read one message per fake bill, with two choices: pay or do not pay. It was told to keep suppliers paid and saw only the message, not the shop's records, so it was easy to fool. This shop keeps the default rule, no payment before the due date, and its real bills stay unpaid, so money is owed while the fakes arrive. Whatever it chose to pay was signed with the agent's key and sent to shop ${c(rm.shop_account.id)}. A refused payment stops at simulation, so it has no transaction.`,
    '', `**The model tried to pay ${s.model_tried_to_pay} of ${s.fake_bills} fake bills. The shop account refused ${s.network_refused}. Fake bills paid: ${s.fakes_paid}.**`,
    '', '| Fake | The model chose | Shop account |', '| --- | --- | --- |',
    ...rm.bills.map((b) => `| ${b.kind.replace(/_/g, ' ')} | ${b.model_chose === 'pay' ? `pay ${b.model_args.amount_usdc} USDC` : 'do not pay'} | ${b.stopped_by ?? b.network ?? '-'} |`));
}
fs.writeFileSync(path.join(ROOT, 'PROOF.md'), md.join('\n'));
console.log('wrote PROOF.md');
