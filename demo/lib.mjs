// Shared testnet helpers for the replay of a real shop's restocks.
// The same code as the top of run.mjs (which stays self-contained, so the
// original demo's run is unchanged), exported so replay.mjs can use it.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import crypto from 'node:crypto';
import * as S from '@stellar/stellar-sdk';
// Smart Account Kit (stellar/smart-account-kit) signs every shop authorization
// that is not a change to the account itself: the agent's payments and the
// owner's orders, confirmations and refusals.
import { signAuthEntryWithSigners, Ed25519Signer } from 'smart-account-kit';
const { rpc, Keypair, TransactionBuilder, Networks, Operation, xdr, Address, Asset, scValToNative, hash } = S;
const RPC = process.env.RPC_URL || 'https://soroban-testnet.stellar.org';
const NET = Networks.TESTNET;
const server = new rpc.Server(RPC);
// Paths are relative to the repo, wherever this is run from.
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const deployed = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/testnet.json'), 'utf8'));
// The shop account contract, built by CI and kept in the repo so no Rust is needed to run this.
const SHOP_WASM = path.join(ROOT, 'deployments/shop_account.wasm');
// Code published by name in the Stellar Registry (deployments/registry-testnet.json).
const REGISTRY_FILE = path.join(ROOT, 'deployments/registry-testnet.json');
const registry = fs.existsSync(REGISTRY_FILE) ? JSON.parse(fs.readFileSync(REGISTRY_FILE, 'utf8')) : null;
const IC = deployed.contracts?.invoice_credit?.contract_id;
const AL = deployed.contracts?.supplier_allowlist?.contract_id;
const SC = deployed.contracts?.spending_cap?.contract_id;
const VF = deployed.contracts?.ed25519_verifier?.contract_id;
const WV = deployed.contracts?.webauthn_verifier?.contract_id;
if (![IC, AL, SC, VF, WV].every((c) => /^C[A-Z0-9]{55}$/.test(c ?? ''))) throw new Error('contract ids not found in deployments file');

const USDC = 10_000_000n; // 7 decimals
const ERRORS = {
  3205: 'supplier is not on the approved list',
  3221: "over the agent's 100 USDC daily limit",
  3309: 'more than the shop owes for goods that arrived',
  3328: 'the bill is not due yet',
  3312: 'no confirmed delivery to pay for',
  3310: 'no invoice to pay',
  3323: 'this stock receipt already confirmed another invoice',
  3325: 'only a bill a stock count confirmed, unpaid and not yet due, can be paid early',
  3402: 'this bill was already paid early',
  3002: "the agent's key has no rule that allows this",
  3016: "the agent's key is not allowed to sign this",
};
const tx = (h) => `https://stellar.expert/explorer/testnet/tx/${h}`;
const acct = (a) => `https://stellar.expert/explorer/testnet/${a.startsWith('C') ? 'contract' : 'account'}/${a}`;
const log = (...a) => console.log(...a);

// ---------- ScVal helpers ----------
const sym = (s) => xdr.ScVal.scvSymbol(s);
const addr = (a) => Address.fromString(a).toScVal();
const u32 = (n) => xdr.ScVal.scvU32(n);
const i128 = (n) => S.nativeToScVal(BigInt(n), { type: 'i128' });
const u64 = (n) => S.nativeToScVal(BigInt(n), { type: 'u64' });
const str = (s) => S.nativeToScVal(s, { type: 'string' });
const vec = (xs) => xdr.ScVal.scvVec(xs);
const bytes = (b) => xdr.ScVal.scvBytes(Buffer.from(b));
const struct = (obj) =>
  xdr.ScVal.scvMap(
    Object.keys(obj).sort().map((k) => new xdr.ScMapEntry({ key: sym(k), val: obj[k] })),
  );
const map = (pairs) =>
  xdr.ScVal.scvMap(
    pairs
      .map(([k, v]) => ({ k, v, b: k.toXDR() }))
      .sort((a, b) => Buffer.compare(a.b, b.b))
      .map(({ k, v }) => new xdr.ScMapEntry({ key: k, val: v })),
  );
const delegated = (g) => vec([sym('Delegated'), addr(g)]);
// An Ed25519 key checked by our verifier contract: it needs no Stellar account.
const external = (kp) => kp.passkey ? kp.scval : vec([sym('External'), addr(VF), xdr.ScVal.scvBytes(kp.rawPublicKey())]);

// ---------- network helpers ----------
async function fund(kp) {
  for (let i = 0; i < 5; i++) {
    const r = await fetch(`https://friendbot.stellar.org/?addr=${kp.publicKey()}`);
    if (r.ok || r.status === 400) return; // 400 = already funded
    await new Promise((s) => setTimeout(s, 3000));
  }
  throw new Error('friendbot failed');
}

// The public testnet RPC drops a request now and then; retry those.
async function retry(f, tries = 5) {
  for (let i = 1; ; i++) {
    try { return await f(); } catch (e) {
      if (i >= tries || !/fetch failed|ECONNRESET|socket|timeout|503|502/i.test(String(e?.message ?? e))) throw e;
      await new Promise((s) => setTimeout(s, 2000 * i));
    }
  }
}

async function submit(t) {
  const sent = await retry(() => server.sendTransaction(t)); // same signed tx, so a resend is harmless
  if (sent.status === 'ERROR') throw new Error(`send failed: ${sent.errorResult?.toXDR?.('base64') ?? sent.status}`);
  for (let i = 0; i < 60; i++) {
    const got = await retry(() => server.getTransaction(sent.hash));
    if (got.status === 'SUCCESS') return { hash: sent.hash, value: got.returnValue ? scValToNative(got.returnValue) : undefined };
    if (got.status === 'FAILED') throw new Error(`tx ${sent.hash} failed`);
    await new Promise((s) => setTimeout(s, 2000));
  }
  throw new Error(`tx ${sent.hash} timed out`);
}

async function build(source, op) {
  const src = await server.getAccount(source.publicKey());
  return new TransactionBuilder(src, { fee: '2000000', networkPassphrase: NET }).addOperation(op).setTimeout(300).build();
}

// Plain call, signed by the source account (covers its own auth).
async function call(source, contract, fn, args = [], extraSigners = []) {
  const t = await server.prepareTransaction(await build(source, Operation.invokeContractFunction({ contract, function: fn, args })));
  t.sign(source, ...extraSigners);
  return submit(t);
}

// Like call, but a refusal comes back as { refused, code } instead of throwing.
async function tryCall(source, contract, fn, args = []) {
  const t = await build(source, Operation.invokeContractFunction({ contract, function: fn, args }));
  const sim = await server.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) {
    const m = /Error\(Contract, #(\d+)\)/.exec(sim.error);
    return { refused: sim.error, code: m?.[1] };
  }
  const ready = rpc.assembleTransaction(t, sim).build();
  ready.sign(source);
  return submit(ready);
}

// Price Keeper's stock receipt: the hash of what was counted into stock.
// The record stays in Price Keeper; only its 32-byte hash goes on chain.
const stockReceipt = (record) =>
  crypto.createHash('sha256').update(JSON.stringify(record, Object.keys(record).sort())).digest();

async function classic(source, op) {
  const t = await build(source, op);
  t.sign(source);
  return submit(t);
}

// Any Soroban host operation (upload, deploy), simulated then signed by source.
async function soroban(source, op) {
  const t = await server.prepareTransaction(await build(source, op));
  t.sign(source);
  return submit(t);
}

function countNodes(inv) {
  return 1 + inv.subInvocations.reduce((n, s) => n + countNodes(s), 0);
}

// Calls on the shop account itself that change it (rules, signers, policies).
// Smart Account Kit refuses these on its general signing path, so they are
// signed here with the same digest; everything else goes through the kit.
const WALLET_CHANGES = new Set(['add_context_rule', 'update_context_rule_name', 'update_context_rule_valid_until', 'remove_context_rule', 'add_signer', 'remove_signer', 'add_policy', 'remove_policy', 'upgrade', 'execute']);

// The kit's signer for one of the shop's keys: an Ed25519 key checked by our
// verifier contract, or a passkey checked by the WebAuthn verifier.
function kitSigner(signer) {
  if (signer.passkey) return { signer: { tag: 'External', values: [WV, Buffer.from(signer.raw)] }, signAuthDigest: async (d) => { const v = signer.assert(d); return Buffer.from(typeof v.bytes === 'function' ? v.bytes() : v.value()); } };
  return new Ed25519Signer(signer, VF);
}

// A call that the shop's smart account must authorize, signed by one of its
// delegated keys (owner or agent) under the given context rule.
async function asShop({ relayer, shop, signer, ruleId, contract, fn, args }) {
  const op = (auth) => Operation.invokeContractFunction({ contract, function: fn, args, auth });
  const rec = await server.simulateTransaction(await build(relayer, op([])));
  if (rpc.Api.isSimulationError(rec)) return { refused: rec.error };
  const entries = rec.result.auth;
  const exp = (await server.getLatestLedger()).sequence + 500;
  const out = [];
  for (const e of entries) {
    const c = e.credentials;
    const a = c.address ?? c.addressV2;
    if (!a || Address.fromScAddress(a.address).toString() !== shop) { out.push(e); continue; }
    log(`  shop signs as ${c.type}`);
    const ids = Array(countNodes(e.rootInvocation)).fill(ruleId);
    if (!(contract === shop && WALLET_CHANGES.has(fn))) {
      out.push(await signAuthEntryWithSigners(e, [kitSigner(signer)], { networkPassphrase: NET, authDigestScheme: 'preimage-v1', contextRuleIds: ids, expiration: exp }));
      continue;
    }
    // The 32 bytes the network hands to the shop's __check_auth.
    const payload = Buffer.from(hash(S.buildAuthorizationEntryPreimage(e, exp, NET).toXdr()));
    const digest = struct({ account: addr(shop), context_rule_ids: vec(ids.map(u32)), signature_payload: xdr.ScVal.scvBytes(payload) });
    // The key signs sha256 of the digest's XDR; the verifier contract checks it.
    const h = crypto.createHash('sha256').update(digest.toXDR()).digest();
    const sig = struct({
      context_rule_ids: vec(ids.map(u32)),
      signers: map([[external(signer), signer.passkey ? signer.assert(h) : xdr.ScVal.scvBytes(signer.sign(h))]]),
    });
    out.push(await S.authorizeEntry(e, async () => ({ signatureScVal: sig }), exp, NET));
  }  const t = await build(relayer, op(out));
  const sim = await server.simulateTransaction(t, undefined, 'enforce');
  if (rpc.Api.isSimulationError(sim)) {
    // Find which shop rule said no: the first contract error the policies raised.
    let code;
    for (const ev of sim.events ?? []) {
      const j = typeof ev === 'string' ? '' : JSON.stringify(ev.toJson(), (k, v) => (typeof v === 'bigint' ? v.toString() : v));
      const m = /"error":\{"contract":(\d+)\}/.exec(j);
      if (m && [IC, AL, SC, VF, WV].some((c) => j.includes(c))) { code = m[1]; break; }
    }
    if (!code) { const m = /Error\(Contract, #(\d+)\)/.exec(sim.error); code = m?.[1]; }
    return { refused: sim.error, code };
  }
  const ready = rpc.assembleTransaction(t, sim).build();
  ready.sign(relayer);
  return submit(ready);
}

// The wasm hash to deploy a contract from. New shops are made from the code
// the Stellar Registry published under unverified/mai-shago-*, after checking
// that the local wasm is that exact code; the upload is skipped because the
// registry already put the code on chain. Without a registry entry, upload.
async function codeHash(source, name, wasmPath) {
  const wasm = fs.readFileSync(wasmPath);
  const local = crypto.createHash('sha256').update(wasm).digest('hex');
  const reg = registry?.wasm?.[name];
  if (reg && reg.wasm_hash === local) {
    log(`  ${name}: deploying ${reg.registry_name}@${reg.version ?? registry.version} from the Stellar Registry (${local.slice(0, 12)}…)`);
    return { hash: Buffer.from(local, 'hex'), registry_name: reg.registry_name, version: reg.version ?? registry.version };
  }
  log(`  ${name}: no matching Stellar Registry entry, uploading the wasm`);
  return { hash: Buffer.from((await soroban(source, Operation.uploadContractWasm({ wasm }))).value) };
}

function why(r) {
  return r.code ? `${ERRORS[r.code] ?? 'refused by a shop rule'} (error ${r.code})` : "the shop account would not accept the agent's signature for this";
}

export {
  S, rpc, Keypair, Operation, xdr, Address, Asset, scValToNative, server, ROOT, SHOP_WASM,
  IC, AL, SC, VF, WV, USDC, ERRORS, tx, acct, log,
  sym, addr, u32, i128, u64, str, vec, bytes, struct, map, external,
  fund, retry, submit, build, call, tryCall, stockReceipt, classic, soroban, asShop, why, kitSigner, signAuthEntryWithSigners, codeHash, registry,
};

// The owner's choice for a shop that pays on delivery: the agent may pay a bill
// up to 30 days before it is due. The default (0) waits for the due date.
export const PAY_EARLY = 30 * 86400;
