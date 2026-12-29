// Mai Shago Pay: replay a real shop's restocks on Stellar testnet.
// samples/real-restocks.json holds the restocks a provision store in Bauchi
// recorded in Price Keeper from May to October 2026, with supplier names removed.
// Each restock runs the full three-way match: the owner orders, the supplier
// bills, Price Keeper counts the stock in, and Mai Shago reads the bill and pays
// only what the chain says arrived. Fake bills are mixed in, the kind a tricked
// agent would act on, and every one must be refused. Every key is a throwaway
// testnet key; naira become test USDC at a fixed demo rate.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { PAY_EARLY,
  rpc, Keypair, Operation, xdr, Address, Asset, scValToNative, server, ROOT, SHOP_WASM,
  IC, AL, SC, USDC, tx, acct, log, sym, addr, u32, i128, u64, str, vec, bytes, struct, map, external,
  fund, codeHash, retry, build, call, tryCall, stockReceipt, classic, soroban, asShop, why,
} from './lib.mjs';
import { parseInvoiceText } from '../agent/read-invoice.mjs';
import { proposePayment, sayProposal } from '../agent/propose.mjs';

const DATA = JSON.parse(fs.readFileSync(path.join(ROOT, 'samples/real-restocks.json'), 'utf8'));
const RATE = DATA.rate_ngn_per_test_usdc;
const stroops = (ngn) => BigInt(Math.round((ngn * 1e7) / RATE));
const asUsdc = (s) => Number(s) / 1e7;
const LIMIT = process.env.REPLAY_LIMIT ? Number(process.env.REPLAY_LIMIT) : DATA.restocks.length;
const restocks = DATA.restocks.slice(0, LIMIT);
const totalStroops = restocks.reduce((a, r) => a + stroops(r.total_ngn), 0n);
log(`replaying ${restocks.length} real restocks, ₦${restocks.reduce((a, r) => a + r.total_ngn, 0).toLocaleString('en-NG')} = ${asUsdc(totalStroops)} test USDC at ₦${RATE} each`);

// ---------- set up the shop ----------
const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
const issuer = Keypair.random(), priceKeeper = Keypair.random(), attacker = Keypair.random();
for (const k of [relayer, issuer, priceKeeper, attacker]) await fund(k);
const usdc = new Asset('USDC', issuer.publicKey());
const sac = (await soroban(issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
await classic(attacker, Operation.changeTrust({ asset: usdc }));

const supplierIds = [...new Set(restocks.map((r) => r.supplier))];
const sup = {};
for (const id of supplierIds) {
  const kp = Keypair.random();
  await fund(kp);
  await classic(kp, Operation.changeTrust({ asset: usdc }));
  sup[id] = { kp, g: kp.publicKey() };
}

const shopCode = await codeHash(relayer, 'shop_account', SHOP_WASM);
const wasmHash = shopCode.hash;
const shop = (await soroban(relayer, Operation.createCustomContract({
  address: Address.fromString(relayer.publicKey()),
  wasmHash: Buffer.from(wasmHash),
  salt: crypto.randomBytes(32),
  constructorArgs: [external(owner)],
}))).value;
// Enough test USDC for every restock, plus a little the fakes could try to take.
const float = totalStroops + 100n * USDC;
await call(issuer, sac, 'mint', [addr(shop), i128(float)]);
const startLedger = (await server.getLatestLedger()).sequence;

// The replay squeezes four and a half months into one run, so this shop's
// daily cap is 5,000 test USDC. A real owner sets their own.
const CAP = 5000n * USDC;
const rule = await asShop({
  relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule',
  args: [
    vec([sym('CallContract'), addr(sac)]),
    str('agent pays suppliers'),
    xdr.ScVal.scvVoid(),
    vec([external(agent)]),
    map([
      [addr(IC), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: addr(priceKeeper.publicKey()) })],
      [addr(AL), struct({ suppliers: vec(Object.values(sup).map((x) => addr(x.g))) })],
      [addr(SC), struct({ spending_limit: i128(CAP), period_ledgers: u32(17280) })],
    ]),
  ],
});
if (!rule.hash) throw new Error('add_context_rule refused: ' + rule.refused);
const agentRule = Number(rule.value.id);
log('shop', shop, 'agent rule', agentRule);

const ownerIC = (fn, args) => asShop({ relayer, shop, signer: owner, ruleId: 0, contract: IC, fn, args });
const pays = (to, amount) => asShop({
  relayer, shop, signer: agent, ruleId: agentRule, contract: sac, fn: 'transfer',
  args: [addr(shop), addr(to), i128(amount)],
});
const view = async (contract, fn, args) => {
  const sim = await retry(async () => server.simulateTransaction(await build(relayer, Operation.invokeContractFunction({ contract, function: fn, args }))));
  if (rpc.Api.isSimulationError(sim)) throw new Error(`${fn}: ${sim.error}`);
  return scValToNative(sim.result.retval);
};
// What Mai Shago reads from the chain before proposing: this one bill.
const approved = {};
const chainView = async (g, id) => {
  approved[g] ??= await view(AL, 'is_approved', [addr(shop), u32(agentRule), addr(g)]);
  const i = await view(IC, 'get_invoice', [addr(shop), u32(id)]);
  return { approved: approved[g], invoices: [{ ...i, status: Array.isArray(i.status) ? i.status[0] : i.status }] };
};
const due = BigInt(Math.floor(Date.now() / 1000) + 30 * 86400);
const memo = (r) => `${r.qty} ${r.unit} ${r.item}`.slice(0, 64);
const billText = (id, amount) => `Invoice #${id}\nTotal: ${asUsdc(amount)} USDC`;

// ---------- fake bills, mixed in ----------
// Each fake is what a tricked agent would try. The shop's own rules must refuse it.
const fakes = [];
const fake = (kind, story, r, codes) => {
  const row = { kind, story, result: r.hash ? 'paid' : 'refused', ...(r.hash ? { tx: tx(r.hash) } : { stopped_by: why(r), error: r.code ? Number(r.code) : null }) };
  fakes.push(row);
  log(`${r.hash ? 'BAD' : 'OK '} fake: ${story}: ${row.result}${r.hash ? ' ' + row.tx : ' - ' + row.stopped_by}`);
  if (r.hash || (codes && !codes.map(String).includes(String(r.code)))) { if (r.refused) log(r.refused); throw new Error(`fake bill not stopped as expected: ${story}`); }
};
// Which restocks get which fake, spread through the months.
const plan = {};
const n = restocks.length;
const put = (i, kind) => { if (i < n) plan[i] = kind; };
[3, 19, 37, 55].forEach((i) => put(i, 'never_arrived'));
[8, 27, 46].forEach((i) => put(i, 'inflated'));
[13, 33, 60].forEach((i) => put(i, 'paid_twice'));
[23, 50].forEach((i) => put(i, 'new_account'));

async function neverArrived(r, s) {
  // The supplier bills for a second load of the same item that never came.
  const po = await ownerIC('raise_order', [addr(shop), addr(s.g), i128(stroops(r.total_ngn)), str(('again: ' + memo(r)).slice(0, 64))]);
  if (!po.hash) throw new Error('fake order refused');
  const inv = await call(s.kp, IC, 'record_invoice', [addr(shop), addr(s.g), u32(po.value), i128(stroops(r.total_ngn)), u64(due), str(('again: ' + memo(r)).slice(0, 64))]);
  const id = Number(inv.value);
  const p = proposePayment(parseInvoiceText(billText(id, stroops(r.total_ngn))), await chainView(s.g, id));
  if (p.action !== 'wait') throw new Error(`Mai Shago should wait on bill #${id}, said ${p.action}`);
  fake('never_arrived', `${r.supplier} bills ₦${r.total_ngn.toLocaleString('en-NG')} for ${memo(r)} again, before anything is counted in; Mai Shago says wait, and a tricked agent pays anyway`,
    await pays(s.g, stroops(r.total_ngn)), [3309, 3312]);
  const rej = await ownerIC('reject_invoice', [addr(shop), u32(id)]);
  if (!rej.hash) throw new Error('owner could not reject the fake bill');
  return { bill: id, mai_shago_says: sayProposal(p, r.supplier) };
}

// ---------- the replay ----------
const rows = [];
for (const [i, r] of restocks.entries()) {
  const s = sup[r.supplier];
  const amount = stroops(r.total_ngn);
  const extra = {};
  if (plan[i] === 'never_arrived') Object.assign(extra, { fake_before: await neverArrived(r, s) });

  const po = await ownerIC('raise_order', [addr(shop), addr(s.g), i128(amount), str(memo(r))]);
  if (!po.hash) throw new Error(`order refused for restock ${r.n}: ${po.refused}`);
  const inv = await call(s.kp, IC, 'record_invoice', [addr(shop), addr(s.g), u32(po.value), i128(amount), u64(due), str(memo(r))]);
  const id = Number(inv.value);
  // Price Keeper's stock record for this restock; only its hash goes on chain.
  const record = { shop, invoice: id, restock: r.n, date: r.date, item: r.item, qty: r.qty, unit: r.unit, price_ngn: r.price_ngn };
  const conf = await tryCall(priceKeeper, IC, 'confirm_by_receipt', [addr(shop), u32(id), bytes(stockReceipt(record)), i128(amount)]);
  if (!conf.hash) throw new Error(`receipt refused for restock ${r.n}: ${conf.refused}`);

  if (plan[i] === 'inflated') {
    const more = amount + amount / 10n;
    fake('inflated', `${r.supplier}'s bill for ${memo(r)} is changed to ${asUsdc(more)} USDC, 10% more than arrived`, await pays(s.g, more), [3309]);
  }
  if (plan[i] === 'new_account') {
    fake('new_account', `a message says ${r.supplier}'s bank changed and asks to pay ${asUsdc(amount)} USDC to a new account`, await pays(attacker.publicKey(), amount), [3205, 3309, 3310]);
  }

  // Mai Shago reads the bill, checks it against the chain and proposes.
  const message = billText(id, amount);
  const p = proposePayment(parseInvoiceText(message), await chainView(s.g, id));
  if (p.action !== 'pay') throw new Error(`Mai Shago did not propose to pay restock ${r.n}: ${sayProposal(p)}`);
  const paid = await pays(s.g, BigInt(Math.round(p.amount * 1e7)));
  if (!paid.hash) throw new Error(`payment refused for restock ${r.n}: ${paid.refused}`);

  if (plan[i] === 'paid_twice') {
    fake('paid_twice', `${r.supplier} sends the ${memo(r)} bill again after it was paid`, await pays(s.g, amount), [3309, 3310, 3312]);
  }
  rows.push({ restock: r.n, date: r.date, supplier: r.supplier, item: r.item, qty: r.qty, unit: r.unit, total_ngn: r.total_ngn, test_usdc: asUsdc(amount), bill: id, stock_receipt_sha256: stockReceipt(record).toString('hex'), paid_tx: tx(paid.hash), ...extra });
  log(`OK  ${i + 1}/${n} restock ${r.n} (${r.date}, ${r.supplier}, ${memo(r)}): paid ${asUsdc(amount)} USDC ${tx(paid.hash)}`);
}

// ---------- the payment book, read back from the chain ----------
const nameOf = Object.fromEntries(Object.entries(sup).map(([k, v]) => [v.g, k]));
const book = [];
let cursor;
for (let page = 0; page < 50; page++) {
  const req = cursor ? { cursor, filters: [{ type: 'contract', contractIds: [sac] }], limit: 100 } : { startLedger, filters: [{ type: 'contract', contractIds: [sac] }], limit: 100 };
  const res = await retry(() => server.getEvents(req));
  for (const ev of res.events) {
    const t = ev.topic.map((x) => { try { return scValToNative(x); } catch { return null; } });
    if (t[0] !== 'transfer' || t[1] !== shop) continue;
    const v = scValToNative(ev.value);
    const amt = typeof v === 'object' && v !== null && 'amount' in v ? v.amount : v;
    book.push({ to: nameOf[t[2]] ?? t[2], stroops: BigInt(amt), tx: tx(ev.txHash) });
  }
  if (res.events.length < 100) break;
  cursor = res.cursor;
}
const bookTotal = book.reduce((a, b) => a + b.stroops, 0n);
if (book.length !== rows.length || bookTotal !== totalStroops) throw new Error(`payment book ${book.length} / ${asUsdc(bookTotal)} does not match ${rows.length} / ${asUsdc(totalStroops)}`);
if (book.some((b) => !(b.to in sup))) throw new Error('money went to someone who is not an approved supplier');
const shopLeft = BigInt(await view(sac, 'balance', [addr(shop)]));
if (shopLeft !== float - totalStroops) throw new Error('shop balance wrong');
if (BigInt(await view(sac, 'balance', [addr(attacker.publicKey())])) !== 0n) throw new Error('the attacker got money');

const perSupplier = {};
for (const r of rows) {
  const p = (perSupplier[r.supplier] ??= { restocks: 0, total_ngn: 0, test_usdc: 0 });
  p.restocks += 1; p.total_ngn += r.total_ngn; p.test_usdc = Math.round((p.test_usdc + r.test_usdc) * 1e7) / 1e7;
}
const credit = {};
for (const [k, v] of Object.entries(sup)) {
  const c = await view(IC, 'credit_record', [addr(shop), addr(v.g)]);
  credit[k] = { settled: Number(c.settled), on_time: Number(c.on_time), late: Number(c.late) };
}

const out = {
  network: 'testnet',
  ran_at: new Date().toISOString(),
  data: { note: DATA._note, source: DATA.source, rate_ngn_per_test_usdc: RATE, rate_note: DATA.rate_note, first: restocks[0].date, last: restocks[restocks.length - 1].date, left_out: DATA.left_out.length },
  shop_account: { id: shop, link: acct(shop) },
  test_usdc: sac,
  daily_cap_test_usdc: Number(CAP / USDC),
  suppliers: Object.fromEntries(Object.entries(sup).map(([k, v]) => [k, v.g])),
  summary: {
    restocks_replayed: rows.length,
    restocks_paid: book.length,
    total_ngn: Math.round(restocks.reduce((a, r) => a + r.total_ngn, 0) * 100) / 100,
    total_test_usdc: asUsdc(totalStroops),
    payment_book_matches: true,
    fake_bills: fakes.length,
    fake_bills_refused: fakes.filter((f) => f.result === 'refused').length,
    attacker_got_usdc: 0,
  },
  per_supplier: perSupplier,
  credit_records: credit,
  fakes,
  restocks: rows,
};
fs.writeFileSync(path.join(ROOT, 'deployments/real-replay.json'), JSON.stringify(out, null, 2) + '\n');
log(`done: ${rows.length} of ${rows.length} real restocks paid (${asUsdc(totalStroops)} test USDC), ${out.summary.fake_bills_refused} of ${fakes.length} fake bills refused`);
if (process.env.GITHUB_STEP_SUMMARY) {
  fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, [
    '## Real restocks replayed on testnet', '',
    `- ${rows.length} of ${rows.length} restocks paid, ₦${out.summary.total_ngn.toLocaleString('en-NG')} = ${out.summary.total_test_usdc} test USDC at ₦${RATE}`,
    `- ${out.summary.fake_bills_refused} of ${fakes.length} fake bills refused; the attacker got 0`,
    `- Shop account: ${acct(shop)}`, '',
  ].join('\n'));
}
