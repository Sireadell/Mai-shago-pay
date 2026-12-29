// Mai Shago Pay: Mai Shago pays for its own bill reading with x402.
// On Stellar testnet:
// 1. A bill-reading service answers 402 Payment Required: 0.01 USDC a read.
// 2. Mai Shago pays it with x402 from the shop's own smart account, under a
//    second rule just for reading: the money can go only to the reader, at
//    most 0.05 USDC a day (supplier-allowlist and spending-cap policies).
// 3. An x402 facilitator checks the signed payment and settles it on chain,
//    then the service reads the bill.
// 4. The sixth read of the day is refused by the shop's own cap, and a
//    tricked agent can't use the reading budget to pay anyone else, nor the
//    payment budget to pay the reader.
// Every key is a throwaway testnet key.
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import crypto from 'node:crypto';
import { x402Client, x402HTTPClient } from '@x402/core/client';
import { x402Facilitator } from '@x402/core/facilitator';
import { encodePaymentRequiredHeader, decodePaymentSignatureHeader, encodePaymentResponseHeader } from '@x402/core/http';
import { createEd25519Signer } from '@x402/stellar';
import { ExactStellarScheme as ClientScheme } from '@x402/stellar/exact/client';
import { ExactStellarScheme as FacilitatorScheme } from '@x402/stellar/exact/facilitator';
import { PAY_EARLY, u64,
  S, rpc, Keypair, Operation, xdr, Address, Asset, scValToNative, server, ROOT, SHOP_WASM,
  IC, AL, SC, USDC, tx, acct, log, sym, addr, u32, i128, vec, struct, map, external,
  fund, codeHash, build, call, classic, soroban, asShop, why, kitSigner, signAuthEntryWithSigners,
} from './lib.mjs';
import { parseInvoiceText } from '../agent/read-invoice.mjs';

const NET = 'stellar:testnet';
const PRICE = 100_000n; // 0.01 USDC
const DAILY = 500_000n; // 0.05 USDC
const steps = [];
const step = (what, extra = {}) => { steps.push({ what, ...extra }); log(`OK  ${what}${extra.tx ? ' ' + extra.tx : ''}`); };

// ---------- the shop and its two budgets ----------
const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
const issuer = Keypair.random(), reader = Keypair.random(), facilitatorKey = Keypair.random();
const supplier = Keypair.random(), attacker = Keypair.random();
for (const k of [relayer, issuer, reader, facilitatorKey, supplier, attacker]) await fund(k);
const usdc = new Asset('USDC', issuer.publicKey());
const sac = (await soroban(issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
for (const k of [reader, supplier, attacker]) await classic(k, Operation.changeTrust({ asset: usdc }));
const shopCode = await codeHash(relayer, 'shop_account', SHOP_WASM);
const wasmHash = shopCode.hash;
const shop = (await soroban(relayer, Operation.createCustomContract({
  address: Address.fromString(relayer.publicKey()), wasmHash: Buffer.from(wasmHash), salt: crypto.randomBytes(32), constructorArgs: [external(owner)],
}))).value;
await call(issuer, sac, 'mint', [addr(shop), i128(10n * USDC)]);
log('shop', shop);

// Rule 1, paying suppliers: only approved suppliers, only what arrived.
const payRule = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule', args: [
  vec([sym('CallContract'), addr(sac)]), S.nativeToScVal('agent pays suppliers', { type: 'string' }), xdr.ScVal.scvVoid(), vec([external(agent)]),
  map([
    [addr(IC), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: xdr.ScVal.scvVoid() })],
    [addr(AL), struct({ suppliers: vec([addr(supplier.publicKey())]) })],
    [addr(SC), struct({ spending_limit: i128(100n * USDC), period_ledgers: u32(17280) })],
  ]),
] });
if (!payRule.hash) throw new Error('pay rule refused: ' + payRule.refused);
// Rule 2, paying for bill reading: only the reader, at most 0.05 USDC a day.
const readRule = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule', args: [
  vec([sym('CallContract'), addr(sac)]), S.nativeToScVal('pays bill reader', { type: 'string' }), xdr.ScVal.scvVoid(), vec([external(agent)]),
  map([
    [addr(AL), struct({ suppliers: vec([addr(reader.publicKey())]) })],
    [addr(SC), struct({ spending_limit: i128(DAILY), period_ledgers: u32(17280) })],
  ]),
] });
if (!readRule.hash) throw new Error('read rule refused: ' + readRule.refused);
const PAY = Number(payRule.value.id), READ = Number(readRule.value.id);
step(`the owner gives the agent two budgets: rule ${PAY} pays suppliers for what arrived, rule ${READ} pays only the bill reader, up to ${Number(DAILY) / 1e7} USDC a day`, { tx: tx(readRule.hash) });

// ---------- the x402 facilitator and the bill-reading service ----------
// The stock facilitator accepts a payment only if the transfer is the only
// event. A smart-account payer's own policies also record what they checked
// (the spending cap logs the spend), so this facilitator lets events from the
// shop's own policy contracts through, and still requires exactly one transfer.
const POLICY_CONTRACTS = new Set([AL, SC, IC]);
class PolicyAwareFacilitator extends FacilitatorScheme {
  validateSimulationEvents(events, ...rest) {
    const kept = events.filter((d) => {
      try {
        const ev = d.event;
        if (ev.type.name !== 'contract' || !ev.contractId) return true;
        return !POLICY_CONTRACTS.has(Address.fromScAddress(xdr.ScAddress.scAddressTypeContract(ev.contractId)).toString());
      } catch { return true; }
    });
    return super.validateSimulationEvents(kept, ...rest);
  }
}
const facilitator = new x402Facilitator().register(NET, new PolicyAwareFacilitator([createEd25519Signer(facilitatorKey.secret(), NET)], { maxTransactionFeeStroops: 20_000_000 }));
const requirements = { scheme: 'exact', network: NET, asset: sac, amount: String(PRICE), payTo: reader.publicKey(), maxTimeoutSeconds: 120, extra: { areFeesSponsored: true } };
const paid = [];
const service = http.createServer(async (req, res) => {
  let body = '';
  for await (const c of req) body += c;
  const header = req.headers['payment-signature'];
  if (!header) {
    const pr = { x402Version: 2, error: 'payment required', resource: { url: `http://localhost/read`, description: 'Reads one supplier bill into items and a total', mimeType: 'application/json' }, accepts: [requirements] };
    res.writeHead(402, { 'content-type': 'application/json', 'PAYMENT-REQUIRED': encodePaymentRequiredHeader(pr) });
    return res.end(JSON.stringify(pr));
  }
  try {
    const payload = decodePaymentSignatureHeader(header);
    const v = await facilitator.verify(payload, requirements);
    if (!v.isValid) { res.writeHead(402, { 'content-type': 'application/json' }); return res.end(JSON.stringify({ error: v.invalidReason, message: v.invalidMessage })); }
    const st = await facilitator.settle(payload, requirements);
    if (!st.success) { res.writeHead(402, { 'content-type': 'application/json' }); return res.end(JSON.stringify({ error: st.errorReason })); }
    paid.push(st.transaction);
    // The paid work: read the bill (the plain reader here; with an AI key the
    // same service reads photos).
    const bill = parseInvoiceText(JSON.parse(body).text);
    res.writeHead(200, { 'content-type': 'application/json', 'PAYMENT-RESPONSE': encodePaymentResponseHeader(st) });
    res.end(JSON.stringify(bill));
  } catch (e) {
    res.writeHead(500, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ error: String(e?.message ?? e).slice(0, 300) }));
  }
}).listen(0);
const url = `http://localhost:${service.address().port}/read`;

// ---------- Mai Shago's x402 client, paying from the shop's smart account ----------
// The shop's smart account is the payer. Its signature is not a plain key
// signature: the agent's key signs for rule READ, and the shop's __check_auth
// runs the rule's policies before the transfer can happen.
const get = (o, k) => (typeof o[k] === 'function' ? o[k]() : o[k]);
function countNodes(inv) { return 1 + get(inv, 'subInvocations').reduce((n, c) => n + countNodes(c), 0); }
const shopSigner = {
  address: shop,
  signAuthEntry: async () => { throw new Error('the shop signs through authorizeEntry'); },
  // Signed with Smart Account Kit: the agent's Ed25519 key, for rule READ only.
  authorizeEntry: async (entry, _signer, validUntil, passphrase) => signAuthEntryWithSigners(entry, [kitSigner(agent)], {
    networkPassphrase: passphrase, authDigestScheme: 'preimage-v1',
    contextRuleIds: Array(countNodes(get(entry, 'rootInvocation'))).fill(READ), expiration: validUntil,
  }),
};
const client = new x402HTTPClient(new x402Client().setSpendControls(false).register('stellar:*', new ClientScheme(shopSigner)));

async function readBill(text) {
  const first = await fetch(url, { method: 'POST', body: JSON.stringify({ text }) });
  if (first.status !== 402) throw new Error('reader did not ask for payment');
  const pr = client.getPaymentRequiredResponse((n) => first.headers.get(n), await first.json());
  let payload;
  try { payload = await client.createPaymentPayload(pr); } catch (e) { return { refused: String(e?.message ?? e) }; }
  const second = await fetch(url, { method: 'POST', body: JSON.stringify({ text }), headers: client.encodePaymentSignatureHeader(payload) });
  const out = await second.json();
  if (second.status !== 200) return { refused: JSON.stringify(out) };
  return { bill: out, settle: client.getPaymentSettleResponse((n) => second.headers.get(n)) };
}

const balance = async (who) => {
  const sim = await server.simulateTransaction(await build(relayer, Operation.invokeContractFunction({ contract: sac, function: 'balance', args: [addr(who)] })));
  return BigInt(scValToNative(sim.result.retval));
};
const reads = [];
for (let n = 1; n <= 5; n++) {
  const text = `Invoice #${n}\n${n * 2} bags rice x 10 = ${n * 20}\nTotal: ${n * 20} USDC`;
  const r = await readBill(text);
  if (!r.bill) throw new Error(`read ${n} refused: ${r.refused}`);
  if (r.bill.total !== n * 20) throw new Error(`read ${n} wrong total ${r.bill.total}`);
  reads.push({ read: n, total_read: r.bill.total, paid_usdc: Number(PRICE) / 1e7, tx: tx(r.settle.transaction) });
  step(`read ${n}: Mai Shago pays the reader ${Number(PRICE) / 1e7} USDC with x402 from the shop account and gets the bill back (total ${r.bill.total})`, { tx: tx(r.settle.transaction) });
}
const tricks = [];
const trick = (story, refused, codes) => {
  const row = { story, result: refused.hash ? 'paid' : 'refused', ...(refused.hash ? { tx: tx(refused.hash) } : { stopped_by: refused.code ? why(refused) : String(refused.refused ?? '').slice(0, 160) }) };
  tricks.push(row);
  log(`${refused.hash ? 'BAD' : 'OK '} trick: ${story}: ${row.result}`);
  if (refused.hash || (codes && refused.code && !codes.map(String).includes(String(refused.code)))) throw new Error('trick not stopped: ' + story);
};
// Sixth read of the day: over the reading budget.
const sixth = await readBill('Invoice #6\nTotal: 120 USDC');
if (sixth.bill) throw new Error('sixth read was paid');
trick('a sixth bill read in one day, over the 0.05 USDC reading budget', { refused: sixth.refused, code: /#(32\d\d)/.exec(sixth.refused)?.[1] });
trick('a tricked agent uses the reading budget to pay someone else', await asShop({ relayer, shop, signer: agent, ruleId: READ, contract: sac, fn: 'transfer', args: [addr(shop), addr(attacker.publicKey()), i128(PRICE)] }), [3205, 3221]);
trick('a tricked agent uses the supplier budget to pay the reader', await asShop({ relayer, shop, signer: agent, ruleId: PAY, contract: sac, fn: 'transfer', args: [addr(shop), addr(reader.publicKey()), i128(PRICE)] }), [3205, 3309, 3310]);
const readerGot = await balance(reader.publicKey());
if (readerGot !== 5n * PRICE) throw new Error(`reader got ${readerGot}`);
if ((await balance(attacker.publicKey())) !== 0n) throw new Error('attacker got money');
service.close();

const out = {
  network: 'testnet', ran_at: new Date().toISOString(),
  shop_account: { id: shop, link: acct(shop) }, test_usdc: sac,
  reader: { address: reader.publicKey(), price_usdc: Number(PRICE) / 1e7, link: acct(reader.publicKey()) },
  rules: { pay_suppliers: PAY, pay_reader: READ, reading_budget_usdc_per_day: Number(DAILY) / 1e7 },
  summary: { reads_paid: reads.length, reader_got_usdc: Number(readerGot) / 1e7, tricks: tricks.length, tricks_refused: tricks.filter((t) => t.result === 'refused').length },
  reads, tricks, steps,
};
fs.writeFileSync(path.join(ROOT, 'deployments/x402-reader.json'), JSON.stringify(out, null, 2) + '\n');
log(`done: ${reads.length} bill reads paid with x402 from the shop account, ${out.summary.tricks_refused} of ${tricks.length} tricks refused`);
if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, ['## Bill reads paid with x402 on testnet', '', `- ${reads.length} reads at ${Number(PRICE) / 1e7} USDC, paid from the shop's smart account under its reading rule`, `- ${out.summary.tricks_refused} of ${tricks.length} tricks refused`, `- Shop: ${acct(shop)}`, ''].join('\n'));
