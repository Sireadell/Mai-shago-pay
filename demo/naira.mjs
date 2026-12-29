// Mai Shago Pay: a naira restock on Stellar testnet, priced by Reflector.
// Reflector's fiat oracle lists NGN on mainnet but not on testnet. This run
// reads Reflector's live mainnet NGN price (read-only, nothing sent), copies it
// with its own timestamp into a small testnet price feed (contracts/test-price-feed),
// and runs one of the shop's real restocks in naira through naira-price:
// 1. The owner orders 3 cartons of YUGO for ₦21,450; the order cap is set in
//    USDC at today's rate.
// 2. The supplier bills ₦21,450; only 2 cartons arrive, so the stock app counts
//    ₦14,300 in, at the bill's own rate.
// 3. The agent pays only what arrived; paying the full bill is refused.
// 4. The price feed goes stale, and a new bill is refused until it is fresh.
// Every key is a throwaway testnet key; the USDC is test USDC.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import * as S from '@stellar/stellar-sdk';
import { PAY_EARLY,
  rpc, Keypair, Operation, xdr, Address, Asset, scValToNative, server, ROOT, SHOP_WASM,
  IC, AL, SC, USDC, tx, acct, log, sym, addr, u32, i128, u64, str, vec, bytes, struct, map, external,
  fund, codeHash, build, call, classic, soroban, asShop, why,
} from './lib.mjs';

const REFLECTOR = 'CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC';
const MAINNET_RPC = process.env.MAINNET_RPC || 'https://mainnet.sorobanrpc.com';
const REL = (n) => path.join(ROOT, 'target/wasm32v1-none/release', `${n}.wasm`);
const steps = [];
const step = (what, r) => { steps.push({ what, tx: r?.hash ? tx(r.hash) : null }); log(`OK  ${what}${r?.hash ? ' ' + tx(r.hash) : ''}`); return r; };

// ---------- Reflector's live NGN price on mainnet (read only) ----------
const main = new rpc.Server(MAINNET_RPC);
async function mainRead(fn, args = []) {
  const t = new S.TransactionBuilder(new S.Account(Keypair.random().publicKey(), '0'), { fee: '100', networkPassphrase: S.Networks.PUBLIC })
    .addOperation(new S.Contract(REFLECTOR).call(fn, ...args)).setTimeout(30).build();
  const sim = await main.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) throw new Error(`Reflector ${fn}: ${sim.error}`);
  return scValToNative(sim.result.retval);
}
const NGN = xdr.ScVal.scvVec([xdr.ScVal.scvSymbol('Other'), xdr.ScVal.scvSymbol('NGN')]);
let ngn = await mainRead('lastprice', [NGN]);
const decimals = Number(await mainRead('decimals'));
if (!ngn) throw new Error('Reflector has no NGN price');
const perUsd = 10 ** decimals / Number(ngn.price);
log(`Reflector NGN on mainnet: ${ngn.price} (${decimals} decimals) = about ₦${perUsd.toFixed(0)} per USD, at ${new Date(Number(ngn.timestamp) * 1000).toISOString()}`);

// ---------- the price feed, naira-price and the shop ----------
const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
const issuer = Keypair.random(), priceKeeper = Keypair.random(), supplier = Keypair.random();
for (const k of [relayer, issuer, priceKeeper, supplier]) await fund(k);
const usdc = new Asset('USDC', issuer.publicKey());
const sac = (await soroban(issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
await classic(supplier, Operation.changeTrust({ asset: usdc }));
const deploy = async (name, args) => {
  const code = await codeHash(relayer, name, REL(name));
  return { id: (await soroban(relayer, Operation.createCustomContract({ address: Address.fromString(relayer.publicKey()), wasmHash: code.hash, salt: crypto.randomBytes(32), constructorArgs: args }))).value, code };
};
const feed = await deploy('test_price_feed', [addr(relayer.publicKey()), u32(decimals)]);
// Copy Reflector's latest mainnet price (with its own timestamp) into the feed.
async function refresh() {
  ngn = await mainRead('lastprice', [NGN]);
  return call(relayer, feed.id, 'set_ngn', [i128(BigInt(ngn.price)), u64(BigInt(ngn.timestamp))]);
}
step(`Reflector's mainnet NGN price is copied into the testnet price feed with Reflector's own timestamp (about ₦${perUsd.toFixed(0)} per USD)`,
  await call(relayer, feed.id, 'set_ngn', [i128(BigInt(ngn.price)), u64(BigInt(ngn.timestamp))]));
const np = await deploy('naira_price', [addr(feed.id), addr(IC), u64(900)]);
log('naira-price', np.id);
const shopCode = await codeHash(relayer, 'shop_account', SHOP_WASM);
const shop = (await soroban(relayer, Operation.createCustomContract({ address: Address.fromString(relayer.publicKey()), wasmHash: shopCode.hash, salt: crypto.randomBytes(32), constructorArgs: [external(owner)] }))).value;
await call(issuer, sac, 'mint', [addr(shop), i128(50n * USDC)]);
const rule = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule', args: [
  vec([sym('CallContract'), addr(sac)]), str('agent pays suppliers'), xdr.ScVal.scvVoid(), vec([external(agent)]),
  map([
    [addr(IC), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: addr(priceKeeper.publicKey()) })],
    [addr(AL), struct({ suppliers: vec([addr(supplier.publicKey())]) })],
    [addr(SC), struct({ spending_limit: i128(100n * USDC), period_ledgers: u32(17280) })],
  ]),
] });
if (!rule.hash) throw new Error('rule refused: ' + rule.refused);
const agentRule = Number(rule.value.id);
step('the shop opens and lets its agent pay this supplier, only for counted stock', rule);
const view = async (contract, fn, args) => {
  const sim = await server.simulateTransaction(await build(relayer, Operation.invokeContractFunction({ contract, function: fn, args })));
  if (rpc.Api.isSimulationError(sim)) throw new Error(`${fn}: ${sim.error}`);
  return scValToNative(sim.result.retval);
};
const kobo = (naira) => BigInt(naira) * 100n;
const asUsdc = (s) => Number(s) / 1e7;

// ---------- one real restock, in naira ----------
const DATA = JSON.parse(fs.readFileSync(path.join(ROOT, 'samples/real-restocks.json'), 'utf8'));
const r = DATA.restocks.find((x) => x.item === 'YUGO') ?? DATA.restocks[0];
const unitNaira = r.price_ngn, qty = r.qty, arrived = Math.max(1, qty - 1);
const item = `${qty} ${r.unit} ${r.item}`;
await refresh();
const order = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: np.id, fn: 'order', args: [addr(shop), addr(supplier.publicKey()), i128(kobo(unitNaira * qty)), str(item)] });
if (!order.hash) throw new Error('order refused: ' + order.refused);
const po = await view(IC, 'get_order', [addr(shop), u32(order.value)]);
step(`the owner orders ${item} for ₦${(unitNaira * qty).toLocaleString('en-NG')} (restock ${r.n} from the shop's records); the order cap is ${asUsdc(po.amount)} USDC at today's rate`, order);
const due = BigInt(Math.floor(Date.now() / 1000) + 30 * 86400);
await refresh();
const bill = await call(supplier, np.id, 'bill', [addr(shop), addr(supplier.publicKey()), u32(order.value), i128(kobo(unitNaira * qty)), u64(due), str(item)]);
const billId = Number(bill.value);
const inv0 = await view(IC, 'get_invoice', [addr(shop), u32(billId)]);
step(`the supplier bills ₦${(unitNaira * qty).toLocaleString('en-NG')}, recorded as ${asUsdc(inv0.amount)} USDC (bill #${billId})`, bill);
const receipt = crypto.createHash('sha256').update(JSON.stringify({ shop, bill: billId, item: r.item, counted: arrived, unit_price_ngn: unitNaira })).digest();
const counted = await call(priceKeeper, np.id, 'count_in', [addr(shop), u32(billId), bytes(receipt), i128(kobo(unitNaira * arrived))]);
const inv = await view(IC, 'get_invoice', [addr(shop), u32(billId)]);
step(`only ${arrived} of ${qty} cartons arrive: Price Keeper counts ₦${(unitNaira * arrived).toLocaleString('en-NG')} in, ${asUsdc(inv.payable)} USDC at the bill's own rate`, counted);

const pays = (amount) => asShop({ relayer, shop, signer: agent, ruleId: agentRule, contract: sac, fn: 'transfer', args: [addr(shop), addr(supplier.publicKey()), i128(amount)] });
const tricks = [];
const full = await pays(BigInt(inv.amount));
if (full.hash) throw new Error('the full bill was paid for a short delivery');
tricks.push({ story: `pay the full ₦${(unitNaira * qty).toLocaleString('en-NG')} bill when only ₦${(unitNaira * arrived).toLocaleString('en-NG')} arrived`, stopped_by: why(full) });
step(`paying the full bill is refused: ${why(full)}`, {});
const paid = await pays(BigInt(inv.payable));
if (!paid.hash) throw new Error('payment refused: ' + paid.refused);
step(`the agent pays ${asUsdc(inv.payable)} USDC, the naira value of what arrived`, paid);

// ---------- a stalled price stops new naira orders ----------
await call(relayer, feed.id, 'set_ngn', [i128(BigInt(ngn.price)), u64(BigInt(ngn.timestamp) - 3600n)]);
const stale = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: np.id, fn: 'order', args: [addr(shop), addr(supplier.publicKey()), i128(kobo(1000)), str('next order')] });
if (stale.hash) throw new Error('an order was priced with a stale rate');
tricks.push({ story: 'order in naira while the price is an hour old', stopped_by: `price older than 15 minutes (error ${stale.code ?? 3501})` });
step(`with the price an hour old, a new naira order is refused (error ${stale.code ?? 3501})`, {});

const out = {
  network: 'testnet', ran_at: new Date().toISOString(),
  reflector_mainnet: { contract: REFLECTOR, ngn_price: String(ngn.price), decimals, priced_at: new Date(Number(ngn.timestamp) * 1000).toISOString(), ngn_per_usd: Math.round(perUsd) },
  price_feed: { id: feed.id, link: acct(feed.id), note: "Testnet stand-in holding Reflector's mainnet NGN price, copied with Reflector's timestamp" },
  naira_price: { id: np.id, link: acct(np.id), code: np.code.registry_name ? `${np.code.registry_name}@${np.code.version}` : 'uploaded from this repo' },
  shop_account: { id: shop, link: acct(shop) },
  restock: { n: r.n, item, ordered_ngn: unitNaira * qty, arrived_ngn: unitNaira * arrived, billed_usdc: asUsdc(inv.amount), paid_usdc: asUsdc(inv.payable), paid_tx: tx(paid.hash) },
  tricks, steps,
};
fs.writeFileSync(path.join(ROOT, 'deployments/naira-testnet.json'), JSON.stringify(out, null, 2) + '\n');
log('done:', JSON.stringify(out.restock));
if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `## Naira restock on testnet\n\n- ${item}: ₦${out.restock.ordered_ngn} billed, ₦${out.restock.arrived_ngn} arrived, ${out.restock.paid_usdc} test USDC paid at Reflector's rate (₦${out.reflector_mainnet.ngn_per_usd} per USD)\n`);
