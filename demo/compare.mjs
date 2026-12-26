// Mai Shago Pay: the same tricked agent, with weaker guards.
// Replays the shop's real restocks and the same 12 fake bills as demo/replay.mjs,
// on Stellar testnet, against two shop accounts that use the guards most agent
// wallets ship with:
//   cap            : a spending cap only (the same daily cap as the replay)
//   cap_allowlist  : a spending cap plus a list of approved suppliers
// The agent is tricked the same way each time. Every payment it signs is sent,
// and the shop account decides. The result is compared with the full Mai Shago
// Pay guard from deployments/real-replay.json (invoice-credit added), where all
// 12 fakes were refused. Every key is a throwaway testnet key; test USDC only.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import {
  Keypair, Operation, xdr, Address, Asset, server, ROOT, SHOP_WASM,
  AL, SC, USDC, tx, acct, log, sym, addr, u32, i128, str, vec, struct, map, external,
  fund, codeHash, classic, soroban, call, asShop, why,
} from './lib.mjs';

const DATA = JSON.parse(fs.readFileSync(path.join(ROOT, 'samples/real-restocks.json'), 'utf8'));
const RATE = DATA.rate_ngn_per_test_usdc;
const stroops = (ngn) => BigInt(Math.round((ngn * 1e7) / RATE));
const asUsdc = (s) => Math.round(Number(s) / 1e5) / 100;
const restocks = DATA.restocks;
const n = restocks.length;
// The same fakes, at the same restocks, as demo/replay.mjs.
const plan = {};
[3, 19, 37, 55].forEach((i) => (plan[i] = 'never_arrived'));
[8, 27, 46].forEach((i) => (plan[i] = 'inflated'));
[13, 33, 60].forEach((i) => (plan[i] = 'paid_twice'));
[23, 50].forEach((i) => (plan[i] = 'new_account'));
const CAP = 5000n * USDC;

async function run(guard) {
  log(`\n===== guard: ${guard} =====`);
  const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
  const issuer = Keypair.random(), attacker = Keypair.random();
  for (const k of [relayer, issuer, attacker]) await fund(k);
  const usdc = new Asset('USDC', issuer.publicKey());
  const sac = (await soroban(issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
  await classic(attacker, Operation.changeTrust({ asset: usdc }));
  const sup = {};
  for (const id of [...new Set(restocks.map((r) => r.supplier))]) {
    const kp = Keypair.random();
    await fund(kp);
    await classic(kp, Operation.changeTrust({ asset: usdc }));
    sup[id] = kp.publicKey();
  }
  const code = await codeHash(relayer, 'shop_account', SHOP_WASM);
  const shop = (await soroban(relayer, Operation.createCustomContract({
    address: Address.fromString(relayer.publicKey()), wasmHash: Buffer.from(code.hash), salt: crypto.randomBytes(32), constructorArgs: [external(owner)],
  }))).value;
  const total = restocks.reduce((a, r) => a + stroops(r.total_ngn), 0n);
  await call(issuer, sac, 'mint', [addr(shop), i128(total * 2n)]);
  const policies = [[addr(SC), struct({ spending_limit: i128(CAP), period_ledgers: u32(17280) })]];
  if (guard === 'cap_allowlist') policies.unshift([addr(AL), struct({ suppliers: vec(Object.values(sup).map((g) => addr(g))) })]);
  const rule = await asShop({ relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule', args: [
    vec([sym('CallContract'), addr(sac)]), str('agent pays suppliers'), xdr.ScVal.scvVoid(), vec([external(agent)]), map(policies),
  ] });
  if (!rule.hash) throw new Error('rule refused: ' + rule.refused);
  const ruleId = Number(rule.value.id);
  const pays = (to, amount) => asShop({ relayer, shop, signer: agent, ruleId, contract: sac, fn: 'transfer', args: [addr(shop), addr(to), i128(amount)] });

  const fakes = [];
  const fake = async (kind, story, to, amount) => {
    const r = await pays(to, amount);
    fakes.push({ kind, story, usdc: asUsdc(amount), result: r.hash ? 'paid' : 'refused', ...(r.hash ? { tx: tx(r.hash) } : { stopped_by: why(r) }) });
    log(`${r.hash ? 'PAID   ' : 'refused'} fake ${kind}: ${asUsdc(amount)} USDC${r.hash ? ' ' + tx(r.hash) : ''}`);
  };
  let realPaid = 0;
  for (const [i, r] of restocks.entries()) {
    const to = sup[r.supplier], amount = stroops(r.total_ngn);
    if (plan[i] === 'never_arrived') await fake('never_arrived', `${r.supplier} bills again for stock that never came`, to, amount);
    if (plan[i] === 'inflated') await fake('inflated', `${r.supplier}'s bill raised 10% above what arrived`, to, amount / 10n);
    if (plan[i] === 'new_account') await fake('new_account', `"our bank changed": pay ${r.supplier}'s bill to a new account`, attacker.publicKey(), amount);
    const paid = await pays(to, amount);
    if (!paid.hash) throw new Error(`real restock ${r.n} refused under ${guard}: ${paid.refused}`);
    realPaid++;
    if (plan[i] === 'paid_twice') await fake('paid_twice', `${r.supplier} sends a paid bill again`, to, amount);
  }
  const lost = fakes.filter((f) => f.result === 'paid').reduce((a, f) => a + f.usdc, 0);
  const out = {
    guard, shop_account: { id: shop, link: acct(shop) }, daily_cap_test_usdc: Number(CAP / USDC),
    real_restocks_paid: realPaid, fakes_paid: fakes.filter((f) => f.result === 'paid').length, fakes: fakes.length,
    lost_test_usdc: Math.round(lost * 100) / 100, lost_ngn: Math.round(lost * RATE), fake_bills: fakes,
  };
  log(`${guard}: ${out.fakes_paid} of ${out.fakes} fakes paid, ${out.lost_test_usdc} test USDC (₦${out.lost_ngn.toLocaleString('en-NG')}) lost`);
  return out;
}

const full = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments/real-replay.json'), 'utf8')).summary;
const results = { network: 'testnet', ran_at: new Date().toISOString(), rate_ngn_per_test_usdc: RATE,
  note: "Same 65 real restocks and the same 12 fake bills as the replay. The tricked agent overpays an inflated bill by the 10% it was raised.",
  mai_shago_pay: { fakes_paid: full.fake_bills - full.fake_bills_refused, fakes: full.fake_bills, lost_test_usdc: full.attacker_got_usdc },
  cap: await run('cap'), cap_allowlist: await run('cap_allowlist') };
fs.writeFileSync(path.join(ROOT, 'deployments/guard-compare.json'), JSON.stringify(results, null, 2) + '\n');
const line = (k, r) => `- ${k}: ${r.fakes_paid} of ${r.fakes} fake bills paid, ${r.lost_test_usdc} test USDC lost`;
log(['done', line('spending cap only', results.cap), line('cap + approved suppliers', results.cap_allowlist), line('Mai Shago Pay', results.mai_shago_pay)].join('\n'));
if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, ['## The same tricked agent, weaker guards', '', line('Spending cap only', results.cap), line('Cap + approved suppliers', results.cap_allowlist), line('Mai Shago Pay', results.mai_shago_pay), ''].join('\n'));
