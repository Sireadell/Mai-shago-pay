// Mai Shago Pay on Stellar mainnet: one real naira restock, paid in real USDC.
// 1. Makes a fresh deployer key and waits for the builder to fund it with XLM
//    (for contract rent and fees) and 1 USDC (the shop's float).
// 2. Uploads and deploys the shop's contracts: invoice-credit, supplier-allowlist,
//    spending-cap, the Ed25519 verifier, naira-price and the shop account.
// 3. The owner orders ₦1,300 of stock in naira, the supplier bills in naira,
//    the stock is counted in, all converted with Reflector's live NGN price.
// 4. The agent pays the supplier in USDC, and only what arrived; a 10% inflated
//    bill is refused first (simulated, nothing sent).
// 5. Everything left goes back to RETURN_TO: the shop's leftover USDC, the
//    supplier's USDC and XLM, and the deployer's XLM. Contract rent is spent.
// Needs: RETURN_TO (a mainnet G address with a USDC trustline), NEED_XLM.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import * as S from '@stellar/stellar-sdk';
import { signAuthEntryWithSigners, Ed25519Signer } from 'smart-account-kit';

const { rpc, Keypair, TransactionBuilder, Networks, Operation, xdr, Address, Asset, scValToNative, StrKey, Horizon } = S;
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const NET = Networks.PUBLIC;
const RPC = process.env.MAINNET_RPC || 'https://mainnet.sorobanrpc.com';
const server = new rpc.Server(RPC);
const horizon = new Horizon.Server('https://horizon.stellar.org');
const RETURN_TO = process.env.RETURN_TO;
const NEED_XLM = Number(process.env.NEED_XLM || 170);
const WAIT_HOURS = Number(process.env.WAIT_HOURS || 5);
const REFLECTOR = 'CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC';
const USDC_ASSET = new Asset('USDC', 'GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN');
const USDC = USDC_ASSET.contractId(NET);
const WASM = (n) => fs.readFileSync(path.join(ROOT, 'target/wasm32v1-none/release', `${n}.wasm`));
const tx = (h) => `https://stellar.expert/explorer/public/tx/${h}`;
const acct = (a) => `https://stellar.expert/explorer/public/${a.startsWith('C') ? 'contract' : 'account'}/${a}`;
const log = (...a) => console.log(...a);
const summary = (t) => process.env.GITHUB_STEP_SUMMARY && fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, t + '\n');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
if (!RETURN_TO || !StrKey.isValidEd25519PublicKey(RETURN_TO)) throw new Error('RETURN_TO must be a mainnet G address');

// ---------- helpers ----------
const sym = (s) => xdr.ScVal.scvSymbol(s), addr = (a) => Address.fromString(a).toScVal(), u32 = (n) => xdr.ScVal.scvU32(Number(n));
const PAY_EARLY = 30 * 86400; // the owner lets the agent pay on delivery
const i128 = (n) => S.nativeToScVal(BigInt(n), { type: 'i128' }), u64 = (n) => S.nativeToScVal(BigInt(n), { type: 'u64' });
const str = (s) => S.nativeToScVal(s, { type: 'string' }), vec = (x) => xdr.ScVal.scvVec(x), bytes = (b) => xdr.ScVal.scvBytes(Buffer.from(b));
const struct = (o) => xdr.ScVal.scvMap(Object.keys(o).sort().map((k) => new xdr.ScMapEntry({ key: sym(k), val: o[k] })));
const map = (pairs) => xdr.ScVal.scvMap(pairs.map(([k, v]) => ({ k, v, b: k.toXDR() })).sort((a, b) => Buffer.compare(a.b, b.b)).map(({ k, v }) => new xdr.ScMapEntry({ key: k, val: v })));
async function submit(t) {
  const sent = await server.sendTransaction(t);
  if (sent.status === 'ERROR') throw new Error(`send failed: ${sent.errorResult?.toXDR?.('base64') ?? sent.status}`);
  for (let i = 0; i < 90; i++) {
    const got = await server.getTransaction(sent.hash);
    if (got.status === 'SUCCESS') return { hash: sent.hash, value: got.returnValue ? scValToNative(got.returnValue) : undefined };
    if (got.status === 'FAILED') throw new Error(`tx ${sent.hash} failed`);
    await sleep(2000);
  }
  throw new Error(`tx ${sent.hash} timed out`);
}
const build = async (source, op) => new TransactionBuilder(await server.getAccount(source.publicKey()), { fee: '1000000', networkPassphrase: NET }).addOperation(op).setTimeout(300).build();
async function soroban(source, op, extra = []) { const t = await server.prepareTransaction(await build(source, op)); t.sign(source, ...extra); return submit(t); }
const call = (source, contract, fn, args) => soroban(source, Operation.invokeContractFunction({ contract, function: fn, args }));
async function classic(source, op) { const t = await build(source, op); t.sign(source); return submit(t); }
async function view(contract, fn, args = []) {
  const sim = await server.simulateTransaction(await build(D, Operation.invokeContractFunction({ contract, function: fn, args })));
  if (rpc.Api.isSimulationError(sim)) throw new Error(`${fn}: ${sim.error}`);
  return scValToNative(sim.result.retval);
}
const balances = async (g) => { try { return (await horizon.loadAccount(g)).balances; } catch { return null; } };
const xlmOf = (b) => Number(b?.find((x) => x.asset_type === 'native')?.balance ?? 0);
const usdcOf = (b) => Number(b?.find((x) => x.asset_code === 'USDC' && x.asset_issuer === USDC_ASSET.getIssuer())?.balance ?? 0);
const hasUsdcLine = (b) => !!b?.some((x) => x.asset_code === 'USDC' && x.asset_issuer === USDC_ASSET.getIssuer());

// ---------- 0. checks before anything is spent ----------
const back = await balances(RETURN_TO);
if (!back) throw new Error(`${RETURN_TO} does not exist on mainnet`);
if (!hasUsdcLine(back)) throw new Error(`${RETURN_TO} has no USDC trustline (Circle USDC), so the USDC could not be sent back. Add one, then run again.`);
const fx = await (async () => { const kp = Keypair.random(); const t = new TransactionBuilder(new S.Account(kp.publicKey(), '0'), { fee: '100', networkPassphrase: NET }).addOperation(new S.Contract(REFLECTOR).call('lastprice', vec([sym('Other'), sym('NGN')]))).setTimeout(30).build(); const sim = await server.simulateTransaction(t); return scValToNative(sim.result.retval); })();
if (!fx || Date.now() / 1000 - Number(fx.timestamp) > 900) throw new Error('Reflector has no fresh NGN price right now');
log('Reflector NGN price', String(fx.price), 'at', new Date(Number(fx.timestamp) * 1000).toISOString());

// ---------- 1. a fresh deployer, funded by the builder ----------
const D = Keypair.random();
log(`\nFUND THIS ADDRESS: ${D.publicKey()}\nSend ${NEED_XLM} XLM first. Once it arrives this run adds a USDC trustline; then send 1 USDC.\n`);
summary(`## Waiting for funds\n\nSend ${NEED_XLM} XLM, then 1 USDC, to \`${D.publicKey()}\`. Everything not spent on contract rent and fees goes back to \`${RETURN_TO}\`.`);
const until = Date.now() + WAIT_HOURS * 3600e3;
let b;
while (Date.now() < until) { b = await balances(D.publicKey()); if (xlmOf(b) >= NEED_XLM) break; await sleep(20000); }
if (xlmOf(b) < NEED_XLM) throw new Error('XLM did not arrive in time; nothing was spent');
log('XLM arrived:', xlmOf(b));
await classic(D, Operation.changeTrust({ asset: USDC_ASSET }));
log('USDC trustline added. Waiting for 1 USDC.');
while (Date.now() < until) { b = await balances(D.publicKey()); if (usdcOf(b) >= 1) break; await sleep(20000); }
if (usdcOf(b) < 1) throw new Error('USDC did not arrive in time');
const startXlm = xlmOf(b);
log('USDC arrived:', usdcOf(b));

const steps = [];
const step = (what, r) => { steps.push({ what, tx: r?.hash ? tx(r.hash) : null }); log(`OK  ${what}${r?.hash ? ' ' + tx(r.hash) : ''}`); return r; };

// ---------- 2. the contracts ----------
const ids = {}, hashes = {};
for (const n of ['invoice_credit', 'supplier_allowlist', 'spending_cap', 'ed25519_verifier', 'naira_price', 'shop_account']) {
  hashes[n] = Buffer.from((await soroban(D, Operation.uploadContractWasm({ wasm: WASM(n) }))).value).toString('hex');
  log('uploaded', n, hashes[n]);
}
const deploy = async (n, args = []) => (await soroban(D, Operation.createCustomContract({ address: Address.fromString(D.publicKey()), wasmHash: Buffer.from(hashes[n], 'hex'), salt: crypto.randomBytes(32), constructorArgs: args }))).value;
for (const n of ['invoice_credit', 'supplier_allowlist', 'spending_cap', 'ed25519_verifier']) ids[n] = await deploy(n);
ids.naira_price = await deploy('naira_price', [addr(REFLECTOR), addr(ids.invoice_credit), u64(900)]);
step('the shop\'s contracts are on mainnet', {});
const owner = Keypair.random(), agent = Keypair.random();
const external = (kp) => vec([sym('External'), addr(ids.ed25519_verifier), xdr.ScVal.scvBytes(kp.rawPublicKey())]);
const shop = await deploy('shop_account', [external(owner)]);
ids.shop_account = shop;
step('the shop account is open; its only owner is an Ed25519 key', {});

// The supplier: a fresh account this run funds and empties again.
const sup = Keypair.random();
await classic(D, Operation.createAccount({ destination: sup.publicKey(), startingBalance: '2' }));
await classic(sup, Operation.changeTrust({ asset: USDC_ASSET }));
step('1 USDC goes into the shop account', await call(D, USDC, 'transfer', [addr(D.publicKey()), addr(shop), i128(10_000_000n)]));

// ---------- signing for the shop (Smart Account Kit, except account changes) ----------
const countNodes = (inv) => 1 + inv.subInvocations.reduce((n, c) => n + countNodes(c), 0);
async function asShop({ signer, ruleId, contract, fn, args, simulateOnly = false }) {
  const op = (auth) => Operation.invokeContractFunction({ contract, function: fn, args, auth });
  const rec = await server.simulateTransaction(await build(D, op([])));
  if (rpc.Api.isSimulationError(rec)) return { refused: rec.error };
  const exp = (await server.getLatestLedger()).sequence + 500;
  const out = [];
  for (const e of rec.result.auth) {
    const a = e.credentials.address ?? e.credentials.addressV2;
    if (!a || Address.fromScAddress(a.address).toString() !== shop) { out.push(e); continue; }
    const idsR = Array(countNodes(e.rootInvocation)).fill(ruleId);
    if (!(contract === shop && fn === 'add_context_rule')) {
      out.push(await signAuthEntryWithSigners(e, [new Ed25519Signer(signer, ids.ed25519_verifier)], { networkPassphrase: NET, authDigestScheme: 'preimage-v1', contextRuleIds: idsR, expiration: exp }));
      continue;
    }
    const payload = Buffer.from(S.hash(S.buildAuthorizationEntryPreimage(e, exp, NET).toXdr()));
    const digest = struct({ account: addr(shop), context_rule_ids: vec(idsR.map(u32)), signature_payload: xdr.ScVal.scvBytes(payload) });
    const h = crypto.createHash('sha256').update(digest.toXDR()).digest();
    const sig = struct({ context_rule_ids: vec(idsR.map(u32)), signers: map([[external(signer), xdr.ScVal.scvBytes(signer.sign(h))]]) });
    out.push(await S.authorizeEntry(e, async () => ({ signatureScVal: sig }), exp, NET));
  }
  const t = await build(D, op(out));
  const sim = await server.simulateTransaction(t, undefined, 'enforce');
  if (rpc.Api.isSimulationError(sim)) { const m = /Error\(Contract, #(\d+)\)/.exec(sim.error); return { refused: sim.error, code: m?.[1] }; }
  if (simulateOnly) return { would_pass: true };
  const ready = rpc.assembleTransaction(t, sim).build();
  ready.sign(D);
  return submit(ready);
}

// ---------- 3. the agent's rule, then a naira restock ----------
const rule = await asShop({ signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule', args: [
  vec([sym('CallContract'), addr(USDC)]), str('agent pays suppliers'), xdr.ScVal.scvVoid(), vec([external(agent)]),
  map([
    [addr(ids.invoice_credit), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: addr(D.publicKey()) })],
    [addr(ids.supplier_allowlist), struct({ suppliers: vec([addr(sup.publicKey())]) })],
    [addr(ids.spending_cap), struct({ spending_limit: i128(20_000_000n), period_ledgers: u32(17280) })],
  ]),
] });
if (!rule.hash) throw new Error('add_context_rule refused: ' + rule.refused);
const agentRule = Number(rule.value.id);
step('the owner lets the agent pay this one supplier, up to 2 USDC a day, only for counted stock', rule);
const KOBO = 130_000n; // ₦1,300
const item = '1 carton LACASERA';
const order = await asShop({ signer: owner, ruleId: 0, contract: ids.naira_price, fn: 'order', args: [addr(shop), addr(sup.publicKey()), i128(KOBO), str(item)] });
if (!order.hash) throw new Error('order refused: ' + order.refused);
step(`the owner orders ${item} for ₦1,300, priced in USDC by Reflector's live NGN rate`, order);
const due = BigInt(Math.floor(Date.now() / 1000) + 30 * 86400);
const bill = await call(sup, ids.naira_price, 'bill', [addr(shop), addr(sup.publicKey()), u32(order.value), i128(KOBO), u64(due), str(item)]);
const billId = Number(bill.value);
step(`the supplier bills ₦1,300 against the order (bill #${billId})`, bill);
const receipt = crypto.createHash('sha256').update(JSON.stringify({ shop, bill: billId, item, naira: 1300, counted_at: new Date().toISOString() })).digest();
const counted = await call(D, ids.naira_price, 'count_in', [addr(shop), u32(billId), bytes(receipt), i128(KOBO)]);
step('the stock is counted in: ₦1,300, at the bill\'s own rate', counted);
const inv = await view(ids.invoice_credit, 'get_invoice', [addr(shop), u32(billId)]);
const payable = BigInt(inv.payable);
const q = await view(ids.naira_price, 'get_bill', [addr(shop), u32(billId)]);

// ---------- 4. the tricked payment is refused, the honest one goes through ----------
const inflated = await asShop({ signer: agent, ruleId: agentRule, contract: USDC, fn: 'transfer', args: [addr(shop), addr(sup.publicKey()), i128(payable + payable / 10n)], simulateOnly: true });
if (inflated.would_pass) throw new Error('an inflated bill would have been paid');
step(`a bill inflated by 10% is refused by the shop's own rules (error ${inflated.code}); nothing was sent`, {});
const paid = await asShop({ signer: agent, ruleId: agentRule, contract: USDC, fn: 'transfer', args: [addr(shop), addr(sup.publicKey()), i128(payable)] });
if (!paid.hash) throw new Error('payment refused: ' + paid.refused);
step(`the agent pays the supplier ${Number(payable) / 1e7} USDC for the ₦1,300 that arrived`, paid);

// ---------- 5. the Stellar Registry on mainnet, then everything back ----------
const registry = {};
try {
  execFileSync('stellar', ['network', 'add', 'mainnet', '--rpc-url', RPC, '--network-passphrase', NET], { stdio: 'inherit' });
  for (const [n, h] of Object.entries(hashes)) {
    const name = `unverified/mai-shago-${n.replace(/_/g, '-')}`;
    execFileSync('stellar', ['registry', 'publish-hash', '--wasm-hash', h, '--wasm-name', name, '--version', process.env.REGISTRY_VERSION || '1.0.0', '--source-account', D.secret(), '--network', 'mainnet'], { stdio: 'inherit' });
    registry[n] = name;
  }
  step('every contract\'s code is published by name in the Stellar Registry on mainnet', {});
} catch (e) { log('registry publish skipped:', String(e?.message ?? e).slice(0, 200)); }

const shopLeft = BigInt(await view(USDC, 'balance', [addr(shop)]));
if (shopLeft > 0n) step(`the owner sends the shop's leftover ${Number(shopLeft) / 1e7} USDC back`, await asShop({ signer: owner, ruleId: 0, contract: USDC, fn: 'transfer', args: [addr(shop), addr(RETURN_TO), i128(shopLeft)] }));
const supUsdc = BigInt(await view(USDC, 'balance', [addr(sup.publicKey())]));
if (supUsdc > 0n) await call(sup, USDC, 'transfer', [addr(sup.publicKey()), addr(RETURN_TO), i128(supUsdc)]);
await classic(sup, Operation.changeTrust({ asset: USDC_ASSET, limit: '0' }));
step('the supplier account sends its USDC and XLM back and closes', await classic(sup, Operation.accountMerge({ destination: RETURN_TO })));
const dUsdc = BigInt(await view(USDC, 'balance', [addr(D.publicKey())]));
if (dUsdc > 0n) await call(D, USDC, 'transfer', [addr(D.publicKey()), addr(RETURN_TO), i128(dUsdc)]);
const endXlm = xlmOf(await balances(D.publicKey()));
await classic(D, Operation.changeTrust({ asset: USDC_ASSET, limit: '0' }));
step(`the deployer sends its remaining ${endXlm.toFixed(2)} XLM back and closes`, await classic(D, Operation.accountMerge({ destination: RETURN_TO })));

const out = {
  network: 'mainnet', ran_at: new Date().toISOString(), rpc: RPC,
  reflector: { contract: REFLECTOR, ngn_price: String(q.price), decimals: Number(q.decimals), priced_at: new Date(Number(q.priced_at) * 1000).toISOString() },
  usdc: { contract: USDC, issuer: USDC_ASSET.getIssuer() },
  contracts: Object.fromEntries(Object.entries(ids).map(([k, v]) => [k, { contract_id: v, wasm_hash: hashes[k], link: acct(v) }])),
  registry,
  restock: { item, naira: 1300, bill: billId, usdc_billed: Number(BigInt(inv.amount)) / 1e7, usdc_paid: Number(payable) / 1e7, paid_tx: tx(paid.hash) },
  xlm_spent: Math.round((startXlm - endXlm) * 100) / 100,
  steps,
};
fs.writeFileSync(path.join(ROOT, 'deployments/mainnet.json'), JSON.stringify(out, null, 2) + '\n');
log('done:', JSON.stringify(out.restock));
summary(`## Mainnet: one real restock paid\n\n- ₦1,300 of ${item}, paid ${out.restock.usdc_paid} USDC: ${out.restock.paid_tx}\n- XLM spent on contract rent and fees: ${out.xlm_spent}\n- Shop: ${acct(shop)}\n`);
