// Mai Shago Pay: live testnet demo.
// Sets up a test shop on Stellar testnet and lets its AI agent try to pay a
// supplier. One payment is allowed; the tricks are refused by the shop's own
// on-chain rules. Every key here is a throwaway testnet key.
import fs from 'node:fs';
import crypto from 'node:crypto';
import * as S from '@stellar/stellar-sdk';

const { rpc, Keypair, TransactionBuilder, Networks, Operation, xdr, Address, Asset, scValToNative, hash } = S;
const RPC = process.env.RPC_URL || 'https://soroban-testnet.stellar.org';
const NET = Networks.TESTNET;
const server = new rpc.Server(RPC);
const deployed = JSON.parse(fs.readFileSync(process.argv[2] || 'deployments/testnet.json', 'utf8'));
const SHOP_WASM = process.argv[3] || 'target/wasm32v1-none/release/shop_account.wasm';
const IC = deployed.contracts?.invoice_credit?.contract_id;
const AL = deployed.contracts?.supplier_allowlist?.contract_id;
if (!/^C[A-Z0-9]{55}$/.test(IC) || !/^C[A-Z0-9]{55}$/.test(AL)) throw new Error('contract ids not found in deployments file');

const USDC = 10_000_000n; // 7 decimals
const ERRORS = {
  3205: 'supplier is not on the approved list',
  3309: 'more than the shop owes for goods that arrived',
  3312: 'no confirmed delivery to pay for',
  3310: 'no invoice to pay',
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

// ---------- network helpers ----------
async function fund(kp) {
  for (let i = 0; i < 5; i++) {
    const r = await fetch(`https://friendbot.stellar.org/?addr=${kp.publicKey()}`);
    if (r.ok || r.status === 400) return; // 400 = already funded
    await new Promise((s) => setTimeout(s, 3000));
  }
  throw new Error('friendbot failed');
}

async function submit(t) {
  const sent = await server.sendTransaction(t);
  if (sent.status === 'ERROR') throw new Error(`send failed: ${JSON.stringify(sent.errorResult?.result?.()?.switch?.()?.name ?? sent)}`);
  for (let i = 0; i < 60; i++) {
    const got = await server.getTransaction(sent.hash);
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
  return 1 + inv.subInvocations().reduce((n, s) => n + countNodes(s), 0);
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
    const c = e.credentials();
    if (c.switch().name !== 'sorobanCredentialsAddress' ||
        Address.fromScAddress(c.address().address()).toString() !== shop) { out.push(e); continue; }
    const creds = c.address();
    creds.signatureExpirationLedger(exp);
    const inv = e.rootInvocation();
    const ids = Array(countNodes(inv)).fill(ruleId);
    const pre = xdr.HashIdPreimage.envelopeTypeSorobanAuthorization(
      new xdr.HashIdPreimageSorobanAuthorization({
        networkId: hash(Buffer.from(NET)),
        nonce: creds.nonce(),
        signatureExpirationLedger: exp,
        invocation: inv,
      }),
    );
    const payload = hash(pre.toXDR());
    const digest = struct({ account: addr(shop), context_rule_ids: vec(ids.map(u32)), signature_payload: xdr.ScVal.scvBytes(payload) });
    creds.signature(struct({
      context_rule_ids: vec(ids.map(u32)),
      signers: map([[delegated(signer.publicKey()), xdr.ScVal.scvBytes(Buffer.alloc(0))]]),
    }));
    out.push(e);
    const nested = new xdr.SorobanAuthorizationEntry({
      credentials: xdr.SorobanCredentials.sorobanCredentialsAddress(new xdr.SorobanAddressCredentials({
        address: Address.fromString(signer.publicKey()).toScAddress(),
        nonce: xdr.Int64.fromString(BigInt.asIntN(64, crypto.randomBytes(8).readBigUInt64BE()).toString()),
        signatureExpirationLedger: 0,
        signature: xdr.ScVal.scvVoid(),
      })),
      rootInvocation: new xdr.SorobanAuthorizedInvocation({
        function: xdr.SorobanAuthorizedFunction.sorobanAuthorizedFunctionTypeContractFn(new xdr.InvokeContractArgs({
          contractAddress: Address.fromString(shop).toScAddress(),
          functionName: '__check_auth',
          args: [digest],
        })),
        subInvocations: [],
      }),
    });
    out.push(await S.authorizeEntry(nested, signer, exp, NET));
  }
  const t = await build(relayer, op(out));
  const sim = await server.simulateTransaction(t, undefined, 'enforce');
  if (rpc.Api.isSimulationError(sim)) return { refused: sim.error };
  const ready = rpc.assembleTransaction(t, sim).build();
  ready.sign(relayer);
  return submit(ready);
}

function why(err) {
  const m = /#(3[23]\d\d)\b/.exec(err || "");
  return m ? `${ERRORS[m[1]] ?? 'refused by a shop rule'} (error ${m[1]})` : 'refused';
}

// ---------- the demo ----------
const relayer = Keypair.random(), owner = Keypair.random(), agent = Keypair.random();
const supplier = Keypair.random(), stranger = Keypair.random(), issuer = Keypair.random();
log('funding throwaway testnet accounts');
for (const k of [relayer, owner, agent, supplier, stranger, issuer]) await fund(k);

const usdc = new Asset('USDC', issuer.publicKey());
const steps = [];
const step = (what, r, expect) => {
  const ok = r.hash ? 'allowed' : 'refused';
  const row = { what, result: ok, expected: expect, ...(r.hash ? { tx: tx(r.hash) } : { reason: why(r.refused) }) };
  steps.push(row);
  log(`${ok === expect ? 'OK ' : 'BAD'} ${what}: ${ok}${r.hash ? ' ' + tx(r.hash) : ' - ' + row.reason}`);
  if (ok !== expect) { if (r.refused) log(r.refused); throw new Error(`unexpected result for: ${what}`); }
};

log('test USDC and trustlines');
const sac = (await soroban(issuer, Operation.createStellarAssetContract({ asset: usdc }))).value;
for (const k of [supplier, stranger]) await classic(k, Operation.changeTrust({ asset: usdc }));

log('deploy the shop smart account');
const wasm = fs.readFileSync(SHOP_WASM);
const wasmHash = (await soroban(relayer, Operation.uploadContractWasm({ wasm }))).value;
const shop = (await soroban(relayer, Operation.createCustomContract({
  address: Address.fromString(relayer.publicKey()),
  wasmHash: Buffer.from(wasmHash),
  salt: crypto.randomBytes(32),
  constructorArgs: [delegated(owner.publicKey())],
}))).value;
log('shop account', shop);
await call(issuer, sac, 'mint', [addr(shop), i128(1000n * USDC)]);

log('owner gives the agent a payment key, limited by both policies');
const rule = await asShop({
  relayer, shop, signer: owner, ruleId: 0, contract: shop, fn: 'add_context_rule',
  args: [
    vec([sym('CallContract'), addr(sac)]),
    str('agent pays approved suppliers'),
    xdr.ScVal.scvVoid(),
    vec([delegated(agent.publicKey())]),
    map([
      [addr(IC), struct({ receipt_confirmer: xdr.ScVal.scvVoid() })],
      [addr(AL), struct({ suppliers: vec([addr(supplier.publicKey())]) })],
    ]),
  ],
});
if (!rule.hash) throw new Error('add_context_rule refused: ' + rule.refused);
const agentRule = Number(rule.value.id);
step('Owner lets the agent pay, only through both policies', rule, 'allowed');

const owner_ = (fn, args) => asShop({ relayer, shop, signer: owner, ruleId: 0, contract: IC, fn, args });
const pays = (to, amount) => asShop({
  relayer, shop, signer: agent, ruleId: agentRule, contract: sac, fn: 'transfer',
  args: [addr(shop), addr(to), i128(amount)],
});
const due = BigInt(Math.floor(Date.now() / 1000) + 7 * 86400);
const sp = supplier.publicKey();

const po1 = await owner_('raise_order', [addr(shop), addr(sp), i128(100n * USDC), str('rice, 10 bags')]);
step('Owner orders 100 USDC of rice', po1, 'allowed');
const inv1 = await call(supplier, IC, 'record_invoice', [addr(shop), addr(sp), u32(po1.value), i128(100n * USDC), u64(due), str('rice, 10 bags')]);
step('Supplier bills 100 USDC against that order', inv1, 'allowed');
const conf = await owner_('confirm_invoice', [addr(shop), u32(inv1.value), i128(70n * USDC)]);
step('Owner confirms only 7 bags (70 USDC) arrived', conf, 'allowed');

step('Agent tries to pay the full 71 USDC', await pays(sp, 71n * USDC), 'refused');
step('Agent pays the 70 USDC that arrived', await pays(sp, 70n * USDC), 'allowed');
step('A tricked agent tries to pay a stranger 10 USDC', await pays(stranger.publicKey(), 10n * USDC), 'refused');

const po2 = await owner_('raise_order', [addr(shop), addr(sp), i128(50n * USDC), str('sugar, 5 bags')]);
step('Owner orders 50 USDC of sugar', po2, 'allowed');
const inv2 = await call(supplier, IC, 'record_invoice', [addr(shop), addr(sp), u32(po2.value), i128(50n * USDC), u64(due), str('sugar, 5 bags')]);
step('Supplier bills 50 USDC before the sugar arrives', inv2, 'allowed');
step('Agent tries to pay for sugar nobody has counted', await pays(sp, 50n * USDC), 'refused');

const bal = async (who) => Number(BigInt((await (async () => {
  const t = await build(relayer, Operation.invokeContractFunction({ contract: sac, function: 'balance', args: [addr(who)] }));
  const sim = await server.simulateTransaction(t);
  return scValToNative(sim.result.retval);
})())) / USDC);
const balances = { shop: await bal(shop), supplier: await bal(sp), stranger: await bal(stranger.publicKey()) };
log('balances (USDC)', balances);
if (balances.supplier !== 70 || balances.shop !== 930 || balances.stranger !== 0) throw new Error('balances wrong');

const out = {
  network: 'testnet',
  ran_at: new Date().toISOString(),
  shop_account: { id: shop, link: acct(shop) },
  test_usdc: { id: sac, issuer: issuer.publicKey() },
  owner: owner.publicKey(), agent: agent.publicKey(), supplier: sp, stranger: stranger.publicKey(),
  agent_rule_id: agentRule,
  policies: { invoice_credit: IC, supplier_allowlist: AL },
  steps, balances_usdc: balances,
};
fs.mkdirSync('deployments', { recursive: true });
fs.writeFileSync('deployments/testnet-demo.json', JSON.stringify(out, null, 2) + '\n');
if (process.env.GITHUB_STEP_SUMMARY) {
  const md = ['## Mai Shago Pay on Stellar testnet', '',
    `Shop account: [${shop}](${acct(shop)})`, '',
    '| Step | Result | Proof |', '|---|---|---|',
    ...steps.map((r) => `| ${r.what} | ${r.result} | ${r.tx ? `[tx](${r.tx})` : r.reason} |`), '',
    `Balances after: shop ${balances.shop} USDC, supplier ${balances.supplier} USDC, stranger ${balances.stranger} USDC.`];
  fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, md.join('\n') + '\n');
}
log('done');
