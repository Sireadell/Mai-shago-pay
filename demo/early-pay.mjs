// Mai Shago Pay: early pay for suppliers, with USDC borrowed from Blend.
// On Stellar testnet, with Blend v2's test pool and test USDC:
// 1. A financier deposits XLM into the early-pay contract, which supplies it
//    to the Blend pool as collateral.
// 2. Three of the shop's real restocks (samples/real-restocks.json) run the
//    three-way match: order, bill, stock counted in by Price Keeper.
// 3. Each supplier sells its stock-checked bill to the early-pay contract and
//    is paid at once, less 2%, with USDC the contract borrows from Blend.
// 4. Tricks are refused: advancing a bill nobody counted in, advancing twice,
//    and the agent paying the supplier for a bill it already sold.
// 5. Mai Shago pays the bills to the early-pay contract, which repays Blend.
//    The financier keeps the margin and takes the collateral back.
// Every key is a throwaway testnet key; naira become test USDC at the replay's rate.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { PAY_EARLY,
  rpc, Keypair, Operation, xdr, Address, Asset, scValToNative, server, ROOT, SHOP_WASM,
  IC, AL, SC, USDC, tx, acct, log, sym, addr, u32, i128, u64, str, vec, bytes, struct, map, external,
  fund, codeHash, retry, build, call, tryCall, stockReceipt, classic, soroban, asShop, why,
} from './lib.mjs';
import { parseInvoiceText } from '../agent/read-invoice.mjs';
import { proposePayment, sayProposal } from '../agent/propose.mjs';

// Blend v2 on testnet, from blend-capital/blend-utils (testnet.contracts.json).
const ids = await retry(() => fetch('https://raw.githubusercontent.com/blend-capital/blend-utils/main/testnet.contracts.json').then((r) => r.json()));
const B = ids.ids ?? ids;
const POOL = process.env.BLEND_POOL || B.TestnetV2;
const BUSDC = B.USDC, XLM = B.XLM;
log('Blend pool', POOL, 'USDC', BUSDC, 'XLM', XLM);
const EP_WASM = path.join(ROOT, 'target/wasm32v1-none/release/early_pay.wasm');
const DISCOUNT_BPS = 200;
const DATA = JSON.parse(fs.readFileSync(path.join(ROOT, 'samples/real-restocks.json'), 'utf8'));
const RATE = DATA.rate_ngn_per_test_usdc;
const stroops = (ngn) => BigInt(Math.round((ngn * 1e7) / RATE));
const asUsdc = (s) => Number(s) / 1e7;
const XLM_UNIT = 10_000_000n;
const req = (type, asset, amount) => struct({ request_type: u32(type), address: addr(asset), amount: i128(amount) });
const steps = [];
const step = (what, r) => { steps.push({ what, tx: r?.hash ? tx(r.hash) : null }); log(`OK  ${what}${r?.hash ? ' ' + tx(r.hash) : ''}`); return r; };

// ---------- people and keys ----------
const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
const priceKeeper = Keypair.random(), financier = Keypair.random(), bank = Keypair.random();
for (const k of [relayer, priceKeeper, financier, bank]) await fund(k);
const view = async (contract, fn, args = []) => {
  const sim = await retry(async () => server.simulateTransaction(await build(relayer, Operation.invokeContractFunction({ contract, function: fn, args }))));
  if (rpc.Api.isSimulationError(sim)) throw new Error(`${fn}: ${sim.error}`);
  return scValToNative(sim.result.retval);
};
// Blend's test USDC is a Stellar asset; accounts that hold it need a trustline.
const [code, issuer] = String(await view(BUSDC, 'name')).split(':');
const usdcAsset = new Asset(code, issuer);
log('Blend test USDC is', `${code}:${issuer}`);

// Three real restocks from three suppliers: each one's biggest under ₦100,000.
const best = {};
for (const r of DATA.restocks) if (r.total_ngn <= 100000 && (!best[r.supplier] || r.total_ngn > best[r.supplier].total_ngn)) best[r.supplier] = r;
const chosen = Object.values(best).sort((a, b) => b.total_ngn - a.total_ngn).slice(0, 3).sort((a, b) => a.n - b.n);
const sup = {};
for (const r of chosen) {
  if (sup[r.supplier]) continue;
  const kp = Keypair.random();
  await fund(kp);
  await classic(kp, Operation.changeTrust({ asset: usdcAsset }));
  sup[r.supplier] = { kp, g: kp.publicKey() };
}
const totalStroops = chosen.reduce((a, r) => a + stroops(r.total_ngn), 0n);
log(`early pay for ${chosen.length} real restocks, ${asUsdc(totalStroops)} test USDC`);

// ---------- the early-pay contract and its Blend collateral ----------
const epCode = await codeHash(relayer, 'early_pay', EP_WASM);
const epHash = epCode.hash;
const EP = (await soroban(relayer, Operation.createCustomContract({
  address: Address.fromString(relayer.publicKey()),
  wasmHash: Buffer.from(epHash),
  salt: crypto.randomBytes(32),
  constructorArgs: [addr(financier.publicKey()), addr(POOL), addr(BUSDC), addr(XLM), addr(IC), u32(DISCOUNT_BPS)],
}))).value;
log('early-pay contract', EP);
const COLLATERAL = 9000n * XLM_UNIT;
step(`financier puts up ${COLLATERAL / XLM_UNIT} XLM, which goes into the Blend pool as collateral`,
  await call(financier, EP, 'deposit_collateral', [i128(COLLATERAL)]));

// ---------- the shop, paying in Blend's test USDC ----------
const shopCode = await codeHash(relayer, 'shop_account', SHOP_WASM);
const wasmHash = shopCode.hash;
const shop = (await soroban(relayer, Operation.createCustomContract({
  address: Address.fromString(relayer.publicKey()),
  wasmHash: Buffer.from(wasmHash),
  salt: crypto.randomBytes(32),
  constructorArgs: [external(owner)],
}))).value;
// The shop's float: a stand-in bank borrows test USDC from the same pool
// against its own XLM and sends it to the shop.
await classic(bank, Operation.changeTrust({ asset: usdcAsset }));
// The financier takes its margin in USDC too.
await classic(financier, Operation.changeTrust({ asset: usdcAsset }));
const float = totalStroops + 20n * USDC;
await call(bank, POOL, 'submit', [addr(bank.publicKey()), addr(bank.publicKey()), addr(bank.publicKey()),
  vec([req(2, XLM, 9000n * XLM_UNIT), req(4, BUSDC, float)])]);
await call(bank, BUSDC, 'transfer', [addr(bank.publicKey()), addr(shop), i128(float)]);
log('shop', shop, 'float', asUsdc(float), 'test USDC');

// The owner approves the suppliers and, to accept early pay, the early-pay contract.
const rule = await asShop({
  relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule',
  args: [
    vec([sym('CallContract'), addr(BUSDC)]),
    str('agent pays suppliers'),
    xdr.ScVal.scvVoid(),
    vec([external(agent)]),
    map([
      [addr(IC), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: addr(priceKeeper.publicKey()) })],
      [addr(AL), struct({ suppliers: vec([...Object.values(sup).map((x) => addr(x.g)), addr(EP)]) })],
      [addr(SC), struct({ spending_limit: i128(1000n * USDC), period_ledgers: u32(17280) })],
    ]),
  ],
});
if (!rule.hash) throw new Error('add_context_rule refused: ' + rule.refused);
const agentRule = Number(rule.value.id);
step('the owner approves the suppliers and the early-pay contract for the agent', rule);
const ownerIC = (fn, args) => asShop({ relayer, shop, signer: owner, ruleId: 0, contract: IC, fn, args });
const pays = (to, amount) => asShop({
  relayer, shop, signer: agent, ruleId: agentRule, contract: BUSDC, fn: 'transfer',
  args: [addr(shop), addr(to), i128(amount)],
});
const due = BigInt(Math.floor(Date.now() / 1000) + 30 * 86400);
const memo = (r) => `${r.qty} ${r.unit} ${r.item}`.slice(0, 64);

const fakes = [];
const fake = (story, r, codes) => {
  const row = { story, result: r.hash ? 'paid' : 'refused', ...(r.hash ? { tx: tx(r.hash) } : { stopped_by: why(r), error: r.code ? Number(r.code) : null }) };
  fakes.push(row);
  log(`${r.hash ? 'BAD' : 'OK '} trick: ${story}: ${row.result}${r.hash ? '' : ' - ' + row.stopped_by}`);
  if (r.hash || (codes && !codes.map(String).includes(String(r.code)))) { if (r.refused) log(r.refused); throw new Error(`trick not stopped as expected: ${story}`); }
};

// The supplier page, driven with a test wallet the way a supplier would with
// Varial or xBull (web/test/wallet.mjs). Set WALLET_SITE to the built site.
const SITE = process.env.WALLET_SITE;
const viaWallet = (s, ...args) => {
  const outp = execFileSync('node', [path.join(ROOT, 'web/test/wallet.mjs'), SITE, shop, s.kp.secret(), EP, ...args.map(String)], { cwd: path.join(ROOT, 'web'), encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  const r = JSON.parse(outp.trim().split('\n').pop());
  if (!r.ok) throw new Error('supplier page: ' + JSON.stringify(r));
  return r;
};

// ---------- bills, stock counts and early pay ----------
const rows = [];
for (const [i, r] of chosen.entries()) {
  const s = sup[r.supplier];
  const amount = stroops(r.total_ngn);
  const po = await ownerIC('raise_order', [addr(shop), addr(s.g), i128(amount), str(memo(r))]);
  if (!po.hash) throw new Error('order refused: ' + po.refused);
  const wallet = SITE && i === chosen.length - 1;
  let id;
  if (wallet) {
    // The last supplier bills from the supplier page, signing with its own wallet.
    const w = viaWallet(s, 'bill', po.value, asUsdc(amount));
    id = Number(w.bill);
    step(`${r.supplier} bills order #${po.value} from the supplier page, signed in its own wallet (bill #${id})`, { hash: w.tx });
  } else {
    id = Number((await call(s.kp, IC, 'record_invoice', [addr(shop), addr(s.g), u32(po.value), i128(amount), u64(due), str(memo(r))])).value);
  }
  if (i === 0) {
    // Before the stock is counted in, nobody can pay the supplier early for it.
    fake(`${r.supplier} asks to be paid early for ${memo(r)} before Price Keeper counts it in`,
      await tryCall(s.kp, EP, 'advance', [addr(shop), u32(id)]), [3325]);
  }
  const record = { shop, invoice: id, restock: r.n, date: r.date, item: r.item, qty: r.qty, unit: r.unit, price_ngn: r.price_ngn };
  const conf = await tryCall(priceKeeper, IC, 'confirm_by_receipt', [addr(shop), u32(id), bytes(stockReceipt(record)), i128(amount)]);
  if (!conf.hash) throw new Error('receipt refused: ' + conf.refused);
  const before = BigInt(await view(BUSDC, 'balance', [addr(s.g)]));
  let adv;
  if (wallet) {
    const w = viaWallet(s, 'advance', id);
    adv = { hash: w.tx, wallet_button: w.button };
    if (!adv.hash) throw new Error('no transaction from the supplier page: ' + JSON.stringify(w));
  } else {
    adv = await tryCall(s.kp, EP, 'advance', [addr(shop), u32(id)]);
  }
  if (!adv.hash) throw new Error(`advance refused for restock ${r.n}: ${adv.refused}`);
  const got = BigInt(await view(BUSDC, 'balance', [addr(s.g)])) - before;
  if (got !== amount * BigInt(10000 - DISCOUNT_BPS) / 10000n) throw new Error(`supplier got ${got}, expected 98% of ${amount}`);
  step(`${r.supplier} sells the stock-checked bill #${id} (${memo(r)}, ${asUsdc(amount)} USDC) and is paid ${asUsdc(got)} USDC from Blend at once`, adv);
  if (i === 0) {
    fake(`${r.supplier} tries to sell bill #${id} a second time`, await tryCall(s.kp, EP, 'advance', [addr(shop), u32(id)]), [3402]);
    fake(`the agent is told to pay ${r.supplier} directly for bill #${id}, which was already sold`, await pays(s.g, amount), [3309]);
  }
  rows.push({ restock: r.n, date: r.date, supplier: r.supplier, item: r.item, qty: r.qty, unit: r.unit, total_ngn: r.total_ngn, bill: id, face_test_usdc: asUsdc(amount), advanced_test_usdc: asUsdc(got), advance_tx: tx(adv.hash), signed_with: wallet ? 'supplier page, own wallet (Stellar Wallets Kit)' : 'script key' });
}
// An owner-only confirmation is not enough: only a second party's stock count is.
{
  const r = chosen[0], s = sup[r.supplier];
  const po = await ownerIC('raise_order', [addr(shop), addr(s.g), i128(5n * USDC), str('owner-only check')]);
  const id = Number((await call(s.kp, IC, 'record_invoice', [addr(shop), addr(s.g), u32(po.value), i128(5n * USDC), u64(due), str('owner-only check')])).value);
  const ok = await ownerIC('confirm_invoice', [addr(shop), u32(id), i128(5n * USDC)]);
  if (!ok.hash) throw new Error('owner confirm refused');
  fake(`${r.supplier} asks for early pay on a bill only the owner confirmed, with no stock count`, await tryCall(s.kp, EP, 'advance', [addr(shop), u32(id)]), [3325]);
}
const owedToBlend = await view(EP, 'positions');
log('early-pay position in Blend', JSON.stringify(owedToBlend, (k, v) => (typeof v === 'bigint' ? v.toString() : v)));

// ---------- Mai Shago pays; the money goes to the lender, which repays Blend ----------
for (const row of rows) {
  const message = `Invoice #${row.bill}\nTotal: ${row.face_test_usdc} USDC`;
  const inv = await view(IC, 'get_invoice', [addr(shop), u32(row.bill)]);
  const p = proposePayment(parseInvoiceText(message), { approved: true, invoices: [{ ...inv, status: Array.isArray(inv.status) ? inv.status[0] : inv.status }] });
  if (p.action !== 'pay') throw new Error(`Mai Shago did not propose to pay bill #${row.bill}: ${sayProposal(p)}`);
  const paid = await pays(EP, BigInt(Math.round(p.amount * 1e7)));
  if (!paid.hash) throw new Error(`payment to the lender refused for bill #${row.bill}: ${paid.refused}`);
  row.paid_to_lender_tx = tx(paid.hash);
  step(`Mai Shago pays bill #${row.bill} (${row.face_test_usdc} USDC) to the early-pay contract, as the shop's rules require`, paid);
}
const repaid = step('the early-pay contract repays Blend', await call(relayer, EP, 'repay', []));
const after = await view(EP, 'positions');
const stillOwed = Object.values(after.liabilities ?? {}).some((d) => BigInt(d) > 0n);
if (stillOwed) throw new Error('Blend is still owed after repay');
const margin = BigInt(await view(BUSDC, 'balance', [addr(EP)]));
const took = await call(financier, EP, 'take_margin', []);
step(`the financier takes the margin, ${asUsdc(margin)} USDC`, took);
const back = 8990n * XLM_UNIT;
step(`the financier takes back ${back / XLM_UNIT} XLM of collateral`, await call(financier, EP, 'withdraw_collateral', [i128(back)]));
for (const row of rows) {
  const inv = await view(IC, 'get_invoice', [addr(shop), u32(row.bill)]);
  row.status = Array.isArray(inv.status) ? inv.status[0] : inv.status;
  if (row.status !== 'Settled') throw new Error(`bill #${row.bill} is ${row.status}`);
}

const out = {
  network: 'testnet',
  ran_at: new Date().toISOString(),
  blend: { pool: POOL, pool_link: acct(POOL), usdc: BUSDC, xlm: XLM, source: 'blend-capital/blend-utils testnet.contracts.json' },
  early_pay: { id: EP, link: acct(EP), discount_bps: DISCOUNT_BPS, code: epCode.registry_name ? `${epCode.registry_name}@${epCode.version}` : 'uploaded' },
  shop_code: shopCode.registry_name ? `${shopCode.registry_name}@${shopCode.version}` : 'uploaded',
  shop_account: { id: shop, link: acct(shop) },
  summary: {
    bills_advanced: rows.length,
    face_test_usdc: asUsdc(totalStroops),
    advanced_test_usdc: rows.reduce((a, r) => a + r.advanced_test_usdc, 0),
    blend_repaid: !stillOwed,
    financier_margin_test_usdc: asUsdc(margin),
    tricks: fakes.length,
    tricks_refused: fakes.filter((f) => f.result === 'refused').length,
  },
  bills: rows,
  tricks: fakes,
  steps,
};
fs.writeFileSync(path.join(ROOT, 'deployments/early-pay.json'), JSON.stringify(out, null, 2) + '\n');
log(`done: ${rows.length} bills paid early from Blend, Blend repaid, ${out.summary.tricks_refused} of ${fakes.length} tricks refused`);
if (process.env.GITHUB_STEP_SUMMARY) {
  fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, [
    '## Early pay from Blend on testnet', '',
    `- ${rows.length} real restocks paid early, ${out.summary.advanced_test_usdc} of ${out.summary.face_test_usdc} test USDC, borrowed from Blend`,
    `- Blend repaid when the shop paid; financier margin ${out.summary.financier_margin_test_usdc} test USDC`,
    `- ${out.summary.tricks_refused} of ${fakes.length} tricks refused`,
    `- Early-pay contract: ${acct(EP)}`, '',
  ].join('\n'));
}
