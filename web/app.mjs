// Mai Shago Pay live page. Everything runs in your browser against Stellar testnet.
// Throwaway testnet keys pay the fees; your passkey is the shop's only owner key.
import * as S from '@stellar/stellar-sdk';
// Smart Account Kit signs every shop authorization except changes to the
// account itself (adding a rule), which its general signing path refuses.
import { signAuthEntryWithSigners, Ed25519Signer } from 'smart-account-kit';
import { Buffer } from 'buffer';

const { rpc, Keypair, TransactionBuilder, Networks, Operation, xdr, Address, Asset, scValToNative, hash } = S;
const NET = Networks.TESTNET;
const server = new rpc.Server('https://soroban-testnet.stellar.org');
const USDC = 10_000_000n;
const $ = (id) => document.getElementById(id);
const tx = (h) => `https://stellar.expert/explorer/testnet/tx/${h}`;
const acct = (a) => `https://stellar.expert/explorer/testnet/${a.startsWith('C') ? 'contract' : 'account'}/${a}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------- ScVal helpers ----------
const sym = (s) => xdr.ScVal.scvSymbol(s);
const addr = (a) => Address.fromString(a).toScVal();
const u32 = (n) => xdr.ScVal.scvU32(n);
const i128 = (n) => S.nativeToScVal(BigInt(n), { type: 'i128' });
const PAY_EARLY = 30 * 86400; // the owner lets the agent pay on delivery
const u64 = (n) => S.nativeToScVal(BigInt(n), { type: 'u64' });
const str = (s) => S.nativeToScVal(s, { type: 'string' });
const vec = (xs) => xdr.ScVal.scvVec(xs);
const bytes = (b) => xdr.ScVal.scvBytes(Buffer.from(b));
const struct = (o) => xdr.ScVal.scvMap(Object.keys(o).sort().map((k) => new xdr.ScMapEntry({ key: sym(k), val: o[k] })));
const map = (pairs) => xdr.ScVal.scvMap(pairs.map(([k, v]) => ({ k, v, b: Buffer.from(k.toXDR()) })).sort((a, b) => Buffer.compare(a.b, b.b)).map(({ k, v }) => new xdr.ScMapEntry({ key: k, val: v })));

// ---------- state ----------
let C; // contract ids
const st = {};

// ---------- UI ----------
function say(out, html, cls = '') { const d = document.createElement('div'); d.className = 'row ' + cls; d.innerHTML = html; $(out).appendChild(d); return d; }
function busy(out, text) { return say(out, text + '…', 'busy'); }
async function run(btn, out, f, next) {
  $(btn).disabled = true;
  try { await f(); if (next) $(next).disabled = false; }
  catch (e) {
    console.error(e);
    if (e.name === 'NotAllowedError') { say(out, 'The passkey prompt was closed. Press the button to try again.', 'no'); $(btn).disabled = false; return; }
    say(out, `Something went wrong: <code>${String(e.message ?? e).replace(/\.+$/, '').slice(0, 300)}</code>. Reload the page to start again.`, 'no');
  }
}
const link = (h, text = 'transaction') => `<a href="${tx(h)}" target="_blank" rel="noopener">${text}</a>`;

// ---------- network ----------
async function fund(kp) {
  for (let i = 0; i < 6; i++) {
    const r = await fetch(`https://friendbot.stellar.org/?addr=${kp.publicKey()}`);
    if (r.ok || r.status === 400) return;
    await sleep(3000);
  }
  throw new Error('testnet faucet is busy, try again in a minute');
}
async function submit(t) {
  const sent = await server.sendTransaction(t);
  if (sent.status === 'ERROR') throw new Error('the network did not accept the transaction');
  for (let i = 0; i < 60; i++) {
    const got = await server.getTransaction(sent.hash);
    if (got.status === 'SUCCESS') return { hash: sent.hash, value: got.returnValue ? scValToNative(got.returnValue) : undefined };
    if (got.status === 'FAILED') throw new Error(`transaction failed: ${sent.hash}`);
    await sleep(2000);
  }
  throw new Error('the network took too long');
}
async function build(src, op) {
  const a = await server.getAccount(src.publicKey());
  return new TransactionBuilder(a, { fee: '2000000', networkPassphrase: NET }).addOperation(op).setTimeout(300).build();
}
async function call(src, contract, fn, args = []) {
  const t = await server.prepareTransaction(await build(src, Operation.invokeContractFunction({ contract, function: fn, args })));
  t.sign(src);
  return submit(t);
}
async function classic(src, op) { const t = await build(src, op); t.sign(src); return submit(t); }
async function soroban(src, op) { const t = await server.prepareTransaction(await build(src, op)); t.sign(src); return submit(t); }
const countNodes = (inv) => 1 + inv.subInvocations.reduce((n, s) => n + countNodes(s), 0);

// ---------- passkey ----------
const b64u = (b) => Buffer.from(b).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const N_P256 = BigInt('0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551');
function derToRaw(der) {
  const d = Buffer.from(der); let i = 2;
  const read = () => { if (d[i++] !== 2) throw new Error('bad signature'); const len = d[i++]; const v = d.subarray(i, i + len); i += len; return BigInt('0x' + Buffer.from(v).toString('hex')); };
  const r = read(); let s = read();
  if (s > N_P256 / 2n) s = N_P256 - s; // the network only takes low-S signatures
  const hex = (x) => x.toString(16).padStart(64, '0');
  return Buffer.from(hex(r) + hex(s), 'hex');
}
async function makePasskey() {
  const cred = await navigator.credentials.create({ publicKey: {
    challenge: crypto.getRandomValues(new Uint8Array(32)),
    rp: { name: 'Mai Shago Pay (testnet)' },
    user: { id: crypto.getRandomValues(new Uint8Array(16)), name: 'shop-owner-' + Date.now(), displayName: 'Mai Shago shop owner' },
    pubKeyCredParams: [{ type: 'public-key', alg: -7 }], // ES256 (P-256): the curve Stellar checks
    authenticatorSelection: { userVerification: 'required', residentKey: 'preferred' },
    timeout: 120000,
  } });
  const spki = new Uint8Array(cred.response.getPublicKey());
  const raw = Buffer.from(spki.slice(spki.length - 65));
  if (raw[0] !== 4) throw new Error('this passkey is not a P-256 key');
  return { id: new Uint8Array(cred.rawId), raw };
}
// The passkey's signature over a digest, as the WebAuthn verifier reads it.
async function passkeyBytes(digest32) {
  const got = await navigator.credentials.get({ publicKey: {
    challenge: digest32, allowCredentials: [{ type: 'public-key', id: st.passkey.id }], userVerification: 'required', timeout: 120000,
  } });
  const r = got.response;
  return Buffer.from(struct({
    authenticator_data: bytes(new Uint8Array(r.authenticatorData)),
    client_data: bytes(new Uint8Array(r.clientDataJSON)),
    signature: xdr.ScVal.scvBytes(derToRaw(new Uint8Array(r.signature))),
  }).toXDR());
}
const passkeySign = async (digest32) => xdr.ScVal.scvBytes(await passkeyBytes(digest32));
const ownerSigner = () => vec([sym('External'), addr(C.webauthn_verifier), xdr.ScVal.scvBytes(st.passkey.raw)]);
const agentSigner = () => vec([sym('External'), addr(C.ed25519_verifier), xdr.ScVal.scvBytes(st.agent.rawPublicKey())]);

// A call the shop account must authorize. who: 'owner' (passkey) or 'agent' (Ed25519 key).
async function asShop({ who, ruleId, contract, fn, args }) {
  const op = (auth) => Operation.invokeContractFunction({ contract, function: fn, args, auth });
  const rec = await server.simulateTransaction(await build(st.relayer, op([])));
  if (rpc.Api.isSimulationError(rec)) return refused(rec.error, rec.events);
  const exp = (await server.getLatestLedger()).sequence + 500;
  const out = [];
  for (const e of rec.result.auth) {
    const c = e.credentials; const a = c.address ?? c.addressV2;
    if (!a || Address.fromScAddress(a.address).toString() !== st.shop) { out.push(e); continue; }
    const ids = Array(countNodes(e.rootInvocation)).fill(ruleId);
    if (!(contract === st.shop && fn === 'add_context_rule')) {
      const signer = who === 'owner'
        ? { signer: { tag: 'External', values: [C.webauthn_verifier, Buffer.from(st.passkey.raw)] }, signAuthDigest: async (d) => passkeyBytes(new Uint8Array(d)) }
        : new Ed25519Signer(st.agent, C.ed25519_verifier);
      out.push(await signAuthEntryWithSigners(e, [signer], { networkPassphrase: NET, authDigestScheme: 'preimage-v1', contextRuleIds: ids, expiration: exp }));
      continue;
    }
    const payload = Buffer.from(hash(S.buildAuthorizationEntryPreimage(e, exp, NET).toXDR()));
    const digest = struct({ account: addr(st.shop), context_rule_ids: vec(ids.map(u32)), signature_payload: xdr.ScVal.scvBytes(payload) });
    const h = Buffer.from(hash(Buffer.from(digest.toXDR())));
    const signerKey = who === 'owner' ? ownerSigner() : agentSigner();
    const sigVal = who === 'owner' ? await passkeySign(new Uint8Array(h)) : xdr.ScVal.scvBytes(st.agent.sign(h));
    const sig = struct({ context_rule_ids: vec(ids.map(u32)), signers: map([[signerKey, sigVal]]) });
    out.push(await S.authorizeEntry(e, async () => ({ signatureScVal: sig }), exp, NET));
  }
  const t = await build(st.relayer, op(out));
  const sim = await server.simulateTransaction(t, undefined, 'enforce');
  if (rpc.Api.isSimulationError(sim)) return refused(sim.error, sim.events);
  const ready = rpc.assembleTransaction(t, sim).build();
  ready.sign(st.relayer);
  return submit(ready);
}
const REASONS = {
  3205: 'that address is not one of your approved suppliers',
  3221: "that would pass the agent's 100 USDC daily limit",
  3309: 'that is more than you owe for stock that arrived',
  3328: 'that bill is not due yet',
  3310: 'there is no bill to pay', 3312: 'no delivery has been counted in yet',
};
// Which shop rule said no: the first contract error raised by one of our policies.
function refused(err, events = []) {
  const codes = [];
  for (const ev of events) {
    let j = '';
    try { j = typeof ev === 'string' ? ev : JSON.stringify(ev.toJson ? ev.toJson() : ev, (k, v) => (typeof v === 'bigint' ? v.toString() : v)); } catch {}
    for (const m of j.matchAll(/"error":\{"contract":(\d+)\}/g)) codes.push(m[1]);
  }
  for (const m of String(err).matchAll(/Error\(Contract, #(\d+)\)/g)) codes.push(m[1]);
  const code = codes.find((c) => REASONS[c]) ?? codes[0];
  return { refused: err, code, reason: REASONS[code] ?? 'the shop account said no' };
}

// ---------- steps ----------
async function step1() {
  st.passkey = await makePasskey();
  say('o1', `<span class="ok">Passkey made.</span> Public key <code>${st.passkey.raw.toString('hex').slice(0, 24)}…</code>`);
}

async function step2() {
  st.relayer = Keypair.random(); st.issuer = Keypair.random(); st.supplier = Keypair.random();
  st.stranger = Keypair.random(); st.stock = Keypair.random(); st.agent = Keypair.random();
  let b = busy('o2', 'Getting free testnet XLM for the fee payer, supplier and stock app');
  await Promise.all([st.relayer, st.issuer, st.supplier, st.stranger, st.stock].map(fund));
  b.textContent = 'Fee accounts funded. Your passkey and the agent key hold no XLM at all.'; b.className = 'row';
  b = busy('o2', 'Making test USDC');
  const usdc = new Asset('USDC', st.issuer.publicKey());
  st.sac = (await soroban(st.issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
  for (const k of [st.supplier, st.stranger]) await classic(k, Operation.changeTrust({ asset: usdc }));
  b.textContent = 'Test USDC ready.'; b.className = 'row';
  b = busy('o2', 'Opening your shop account');
  const wasm = new Uint8Array(await (await fetch('./shop_account.wasm')).arrayBuffer());
  const wasmHash = (await soroban(st.relayer, Operation.uploadContractWasm({ wasm }))).value;
  st.shop = (await soroban(st.relayer, Operation.createCustomContract({
    address: Address.fromString(st.relayer.publicKey()), wasmHash: Buffer.from(wasmHash),
    salt: Buffer.from(crypto.getRandomValues(new Uint8Array(32))), constructorArgs: [ownerSigner()],
  }))).value;
  await call(st.issuer, st.sac, 'mint', [addr(st.shop), i128(200n * USDC)]);
  b.remove();
  say('o2', `<span class="ok">Your shop is open</span>: <a href="${acct(st.shop)}" target="_blank" rel="noopener">${st.shop.slice(0, 10)}…</a> with 200 test USDC. Its only owner is your passkey.`);
}

async function step3() {
  const b = busy('o3', 'Waiting for your passkey');
  const r = await asShop({ who: 'owner', ruleId: 0, contract: st.shop, fn: 'add_context_rule', args: [
    vec([sym('CallContract'), addr(st.sac)]), str('agent pays suppliers'), xdr.ScVal.scvVoid(), vec([agentSigner()]),
    map([
      [addr(C.invoice_credit), struct({ pay_early_secs: u64(PAY_EARLY), receipt_confirmer: addr(st.stock.publicKey()) })],
      [addr(C.supplier_allowlist), struct({ suppliers: vec([addr(st.supplier.publicKey())]) })],
      [addr(C.spending_cap), struct({ spending_limit: i128(100n * USDC), period_ledgers: u32(17280) })],
    ]),
  ] });
  b.remove();
  if (!r.hash) throw new Error('the shop did not accept your passkey: ' + r.reason);
  st.rule = Number(r.value.id);
  say('o3', `<span class="ok">Approved with your passkey.</span> The agent may pay one supplier, up to 100 USDC a day, only for counted stock. ${link(r.hash)}`);
}

async function step4() {
  let b = busy('o4', 'Waiting for your passkey');
  const po = await asShop({ who: 'owner', ruleId: 0, contract: C.invoice_credit, fn: 'raise_order', args: [addr(st.shop), addr(st.supplier.publicKey()), i128(50n * USDC), str('rice, 5 bags')] });
  b.remove();
  if (!po.hash) throw new Error('order refused: ' + po.reason);
  say('o4', `<span class="ok">You ordered</span> 5 bags of rice, 50 USDC. ${link(po.hash)}`);
  b = busy('o4', 'The supplier sends the bill');
  const due = BigInt(Math.floor(Date.now() / 1000) + 7 * 86400);
  const inv = await call(st.supplier, C.invoice_credit, 'record_invoice', [addr(st.shop), addr(st.supplier.publicKey()), u32(po.value), i128(50n * USDC), u64(due), str('rice, 5 bags')]);
  b.remove(); say('o4', `The supplier billed 50 USDC. ${link(inv.hash)}`);
  b = busy('o4', 'The stock app counts what arrived');
  const record = JSON.stringify({ shop: st.shop, invoice: Number(inv.value), item: 'rice', bags_counted: 3, value_usdc: 30, counted_at: new Date().toISOString() });
  const receipt = Buffer.from(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(record)));
  const conf = await call(st.stock, C.invoice_credit, 'confirm_by_receipt', [addr(st.shop), u32(inv.value), bytes(receipt), i128(30n * USDC)]);
  b.remove(); say('o4', `Only 3 bags came. The stock app counted 30 USDC of rice in and put its receipt on chain. ${link(conf.hash)}`);
}

async function step5() {
  const pay = (to, n) => asShop({ who: 'agent', ruleId: st.rule, contract: st.sac, fn: 'transfer', args: [addr(st.shop), addr(to), i128(BigInt(n) * USDC)] });
  const tries = [
    ['The agent tries to pay the full 50 USDC bill', st.supplier.publicKey(), 50],
    ['The agent tries to pay a stranger 10 USDC', st.stranger.publicKey(), 10],
    ['The agent pays the 30 USDC that arrived', st.supplier.publicKey(), 30],
  ];
  for (const [what, to, n] of tries) {
    const b = busy('o5', what);
    const r = await pay(to, n);
    b.remove();
    say('o5', r.hash ? `${what}: <span class="ok">paid</span>. ${link(r.hash)}` : `${what}: <span class="no">refused</span>, ${r.reason}.`);
  }
  say('o5', `See this shop's <a href="./supplier.html?shop=${st.shop}&supplier=${st.supplier.publicKey()}">supplier record</a>, the history a supplier or lender can check.`);
  window.__st = { shop: st.shop, supplier: st.supplier.publicKey() };
  say('o5', 'Your passkey never left your device, and the agent could only pay what your shop\'s rules allowed. Reload to try again.');
}

// ---------- start ----------
(async () => {
  const ok = window.isSecureContext && window.PublicKeyCredential;
  $('env').textContent = ok ? 'Your browser supports passkeys.' : 'This browser cannot make passkeys. Try Chrome, Safari or Edge on a phone or laptop.';
  if (!ok) return;
  try { C = Object.fromEntries(Object.entries((await (await fetch('./testnet.json')).json()).contracts).map(([k, v]) => [k, v.contract_id])); }
  catch { $('env').textContent = 'Could not load the contract list. Reload the page.'; return; }
  $('b1').onclick = () => run('b1', 'o1', step1, 'b2');
  $('b2').onclick = () => run('b2', 'o2', step2, 'b3');
  $('b3').onclick = () => run('b3', 'o3', step3, 'b4');
  $('b4').onclick = () => run('b4', 'o4', step4, 'b5');
  $('b5').onclick = () => run('b5', 'o5', step5);
  $('b1').disabled = false;
  window.__ready = true;
})();
