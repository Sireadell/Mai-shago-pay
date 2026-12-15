// The supplier cashes out to a bank through a Stellar anchor, on testnet.
//
// Uses Stellar's own test anchor (testanchor.stellar.org) and its test asset
// SRT, which stands in for USDC here. The bank side is the anchor's simulated
// bank: no real money and no real naira moves. A real Nigerian anchor would
// speak the same standards (SEP-10 sign-in, SEP-12 details, SEP-6 withdraw).
//
// Writes deployments/anchor-cashout.json with every step and its proof.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as S from '@stellar/stellar-sdk';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ANCHOR = 'https://testanchor.stellar.org';
const PASS = S.Networks.TESTNET;
const horizon = new S.Horizon.Server('https://horizon-testnet.stellar.org');
const EXPERT = 'https://stellar.expert/explorer/testnet';
const steps = [];
const log = (what, extra = {}) => { steps.push({ what, ...extra }); console.log('OK ', what, JSON.stringify(extra)); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function json(url, opts = {}) {
  const r = await fetch(url, opts);
  const t = await r.text();
  let j; try { j = JSON.parse(t); } catch { j = { raw: t.slice(0, 300) }; }
  if (!r.ok) throw new Error(`${opts.method || 'GET'} ${url} -> ${r.status} ${t.slice(0, 300)}`);
  return j;
}

// 1. Read the anchor's stellar.toml.
const toml = await (await fetch(`${ANCHOR}/.well-known/stellar.toml`)).text();
const get = (k) => (toml.match(new RegExp(`^${k}\\s*=\\s*"([^"]+)"`, 'm')) || [])[1];
const AUTH = get('WEB_AUTH_ENDPOINT');
const SEP6 = get('TRANSFER_SERVER');
const KYC = get('KYC_SERVER');
const SIGNING_KEY = get('SIGNING_KEY');
const currencies = [...toml.matchAll(/\[\[CURRENCIES\]\][^[]*?code\s*=\s*"([^"]+)"[^[]*?issuer\s*=\s*"([^"]+)"/g)].map((m) => ({ code: m[1], issuer: m[2] }));
const SRT = currencies.find((c) => c.code === 'SRT');
if (!AUTH || !SEP6 || !SIGNING_KEY || !SRT) throw new Error('anchor toml missing a field: ' + JSON.stringify({ AUTH, SEP6, SIGNING_KEY, SRT }));
log('Read the anchor\'s public settings', { auth: AUTH, transfer: SEP6, kyc: KYC || null, asset: `SRT:${SRT.issuer}` });
const asset = new S.Asset('SRT', SRT.issuer);

// 2. A fresh supplier wallet, funded by friendbot, trusting SRT.
const sup = S.Keypair.random();
await fetch(`https://friendbot.stellar.org?addr=${sup.publicKey()}`);
async function submit(ops, memo) {
  const acct = await horizon.loadAccount(sup.publicKey());
  let b = new S.TransactionBuilder(acct, { fee: '1000', networkPassphrase: PASS });
  for (const o of ops) b = b.addOperation(o);
  if (memo) b = b.addMemo(memo);
  const tx = b.setTimeout(120).build();
  tx.sign(sup);
  const r = await horizon.submitTransaction(tx);
  return `${EXPERT}/tx/${r.hash}`;
}
log('Supplier wallet opened and trusts the anchor\'s test asset', {
  supplier: sup.publicKey(), tx: await submit([S.Operation.changeTrust({ asset })]),
});

// 3. SEP-10: the supplier signs in to the anchor with its wallet key.
const ch = await json(`${AUTH}?account=${sup.publicKey()}`);
const ctx = new S.Transaction(ch.transaction, ch.network_passphrase || PASS);
if (ctx.source !== SIGNING_KEY) throw new Error('challenge not signed by the anchor\'s key');
if (Number(ctx.sequence) !== 0) throw new Error('challenge has a real sequence number');
ctx.sign(sup);
const { token } = await json(AUTH, {
  method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ transaction: ctx.toXDR() }),
});
const H = { Authorization: `Bearer ${token}` };
log('Supplier signed in to the anchor with its wallet key (SEP-10)');

// 4. SEP-12: the anchor's know-your-customer details. Test values only.
if (KYC) {
  const form = {
    account: sup.publicKey(), first_name: 'Test', last_name: 'Supplier', email_address: 'test-supplier@example.com',
    bank_number: '058', bank_account_number: '0123456789',
  };
  try {
    const k = await json(`${KYC}/customer`, { method: 'PUT', headers: { ...H, 'Content-Type': 'application/json' }, body: JSON.stringify(form) });
    log('Supplier sent its (test) bank details to the anchor (SEP-12)', { customer: k.id || null });
  } catch (e) { log('Anchor did not take bank details by SEP-12', { note: String(e.message).slice(0, 200) }); }
}

// 5. Get SRT: deposit from the anchor's simulated bank (SEP-6).
const info = await json(`${SEP6}/info`);
log('Read what the anchor can do (SEP-6 info)', { deposit: Object.keys(info.deposit || {}), withdraw: Object.keys(info.withdraw || {}) });
console.log('    SRT deposit:', JSON.stringify(info.deposit?.SRT), 'withdraw:', JSON.stringify(info.withdraw?.SRT));
const lim = (x, want) => {
  const lo = Number(x?.min_amount || 0), hi = Number(x?.max_amount || want);
  return String(Math.max(lo, Math.min(hi, want)));
};
const depAmount = lim(info.deposit?.SRT, 10);
const pickType = (x) => {
  const t = [...Object.keys(x?.types || {}), ...(x?.fields?.type?.choices || []), ...(x?.funding_methods || [])];
  return t.includes('bank_account') ? 'bank_account' : t[0];
};
const withType = (p, x) => { const t = pickType(x); if (t) { p.type = t; if (x?.funding_methods) p.funding_method = t; } return p; };
async function waitTx(id, until, ms = 240000) {
  const t0 = Date.now(); let last;
  while (Date.now() - t0 < ms) {
    last = (await json(`${SEP6}/transaction?id=${id}`, { headers: H })).transaction;
    console.log('   ', last.kind, last.status);
    if (until.includes(last.status) || /error|expired|refunded/.test(last.status)) return last;
    if (Date.now() - t0 < 7000) console.log('    detail:', JSON.stringify(last).slice(0, 900));
    await sleep(6000);
  }
  return last;
}
const dep = await json(`${SEP6}/deposit?${new URLSearchParams(withType({ asset_code: 'SRT', account: sup.publicKey(), amount: depAmount }, info.deposit?.SRT))}`, { headers: H });
log(`Asked the anchor for a test deposit of ${depAmount} SRT`, { id: dep.id || null, how: dep.how || null });
console.log('    deposit answer:', JSON.stringify(dep).slice(0, 900));
const depDone = dep.id ? await waitTx(dep.id, ['completed'], 60000) : null;
if (KYC) console.log('    customer:', JSON.stringify(await json(`${KYC}/customer?account=${sup.publicKey()}&type=sep6-deposit`, { headers: H }).catch((e) => String(e))).slice(0, 900));
const bal = async () => (await horizon.loadAccount(sup.publicKey())).balances.find((b) => b.asset_code === 'SRT')?.balance || '0';
log('Test deposit status', { status: depDone?.status || 'none', srt_balance: await bal(), tx: depDone?.stellar_transaction_id ? `${EXPERT}/tx/${depDone.stellar_transaction_id}` : null });

// 6. Cash out: withdraw SRT to the (simulated) bank account (SEP-6 withdraw).
// If the test deposit didn't arrive, cash out test XLM instead (the anchor lists it too).
const useSrt = Number(await bal()) > 0;
const code = useSrt ? 'SRT' : 'native';
const wAsset = useSrt ? asset : S.Asset.native();
const amount = Number(lim(info.withdraw?.[code], 5)).toFixed(2);
const wd = await json(`${SEP6}/withdraw?${new URLSearchParams(withType({ asset_code: code, account: sup.publicKey(), amount, dest: '0123456789', dest_extra: '058' }, info.withdraw?.[code]))}`, { headers: H });
console.log('    withdraw answer:', JSON.stringify(wd).slice(0, 900));
// Newer anchors give the address and memo on the transaction once it is ready.
if (!wd.account_id) {
  const t0 = Date.now();
  while (Date.now() - t0 < 180000) {
    const t = (await json(`${SEP6}/transaction?id=${wd.id}`, { headers: H })).transaction;
    console.log('    withdrawal', t.status, t.withdraw_anchor_account ? 'has address' : '');
    if (t.withdraw_anchor_account) { wd.account_id = t.withdraw_anchor_account; wd.memo = t.withdraw_memo; wd.memo_type = t.withdraw_memo_type; break; }
    if (/error|expired/.test(t.status)) break;
    await sleep(6000);
  }
  if (!wd.account_id) {
    // Fall back to the anchor's web flow (SEP-24), driven in headless Chrome.
    const SEP24 = get('TRANSFER_SERVER_SEP0024');
    if (SEP24) {
      const it = await json(`${SEP24}/transactions/withdraw/interactive`, {
        method: 'POST', headers: { ...H, 'Content-Type': 'application/json' },
        body: JSON.stringify({ asset_code: code, account: sup.publicKey(), amount }),
      });
      log('Direct cash-out stalled, so the supplier opened the anchor\'s cash-out page (SEP-24)', { id: it.id });
      const { default: puppeteer } = await import('../web/node_modules/puppeteer-core/lib/esm/puppeteer/puppeteer-core.js');
      const browser = await puppeteer.launch({ executablePath: '/usr/bin/google-chrome', args: ['--no-sandbox'] });
      const page = await browser.newPage();
      await page.goto(it.url, { waitUntil: 'networkidle2', timeout: 60000 });
      const dump = async (tag) => console.log(`    page ${tag}:`, JSON.stringify(await page.evaluate(() => ({
        text: document.body.innerText.slice(0, 600),
        inputs: [...document.querySelectorAll('input,select')].map((i) => [i.name || i.id, i.type, i.value]),
        buttons: [...document.querySelectorAll('button')].map((b) => b.innerText.trim()),
      }))));
      for (let round = 0; round < 4; round++) {
        await dump(round);
        const did = await page.evaluate((amt) => {
          // Test values only: this is Stellar's test anchor and a simulated bank.
          const vals = { amount: amt, name: 'Test', surname: 'Supplier', email: 'test-supplier@example.com', bank: '058', account: '0123456789' };
          const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
          for (const i of document.querySelectorAll('input')) {
            const v = vals[i.name] ?? vals[i.id];
            if (v && !i.value) { set.call(i, v); i.dispatchEvent(new Event('input', { bubbles: true })); i.dispatchEvent(new Event('change', { bubbles: true })); }
          }
          const b = [...document.querySelectorAll('button')].find((x) => /submit|continue|confirm|next|withdraw/i.test(x.innerText) && !x.disabled);
          if (b) { b.click(); return b.innerText.trim(); }
          return null;
        }, amount);
        console.log('    pressed:', did);
        if (!did) break;
        await sleep(5000);
      }
      await browser.close();
      const t0 = Date.now();
      while (Date.now() - t0 < 120000) {
        const t = (await json(`${SEP24}/transaction?id=${it.id}`, { headers: H })).transaction;
        console.log('    web withdrawal', t.status, t.withdraw_anchor_account ? 'has address' : '');
        if (t.withdraw_anchor_account) { wd.id = it.id; wd.sep24 = true; wd.account_id = t.withdraw_anchor_account; wd.memo = t.withdraw_memo; wd.memo_type = t.withdraw_memo_type; break; }
        if (/error|expired/.test(t.status)) break;
        await sleep(6000);
      }
    }
  }
  if (!wd.account_id) {
    const out = { ran_at: new Date().toISOString(), anchor: ANCHOR, supplier: sup.publicKey(), cashed_out: false, stopped_at: 'the test anchor never gave a cash-out address', steps };
    fs.writeFileSync(path.join(ROOT, 'deployments/anchor-cashout.json'), JSON.stringify(out, null, 2));
    console.log('CASH-OUT NOT COMPLETED: anchor gave no address'); process.exit(1);
  }
}
const memo = wd.memo_type === 'hash' ? S.Memo.hash(Buffer.from(wd.memo, 'base64').toString('hex'))
  : wd.memo_type === 'id' ? S.Memo.id(String(wd.memo)) : wd.memo ? S.Memo.text(String(wd.memo)) : null;
const payTx = await submit([S.Operation.payment({ destination: wd.account_id, asset: wAsset, amount })], memo);
log(`Supplier sent ${amount} ${useSrt ? 'SRT' : 'test XLM'} to the anchor to cash out to its bank`, { id: wd.id, tx: payTx });
const wdDone = wd.sep24
  ? await (async () => { const t0 = Date.now(); let t; while (Date.now() - t0 < 240000) { t = (await json(`${get('TRANSFER_SERVER_SEP0024')}/transaction?id=${wd.id}`, { headers: H })).transaction; console.log('    web withdrawal', t.status); if (t.status === 'completed' || /error|expired|refunded/.test(t.status)) break; await sleep(6000); } return t; })()
  : await waitTx(wd.id, ['completed']);
log('Cash-out status at the anchor', { status: wdDone?.status, amount_out: wdDone?.amount_out || null, srt_left: await bal() });

const out = { ran_at: new Date().toISOString(), anchor: ANCHOR, asset_cashed_out: useSrt ? 'SRT' : 'XLM', note: 'Stellar test anchor with test assets; the bank is simulated. No real money or naira.', supplier: sup.publicKey(), cashed_out: wdDone?.status === 'completed', steps };
fs.writeFileSync(path.join(ROOT, 'deployments/anchor-cashout.json'), JSON.stringify(out, null, 2));
console.log(out.cashed_out ? 'CASH-OUT COMPLETED' : 'CASH-OUT NOT COMPLETED: ' + wdDone?.status);
if (!out.cashed_out) process.exit(1);
