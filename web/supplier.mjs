// Supplier record: one shop's bills with one supplier, read from Stellar testnet.
// With their own wallet (Varial, xBull, Lobstr... through Stellar Wallets Kit),
// the supplier can also bill an open order and sell a stock-checked bill for
// early pay. The shop's invoice policy accepts a bill only with the supplier's
// own signature, so nobody else, the shop's agent included, can bill in their name.
import * as S from '@stellar/stellar-sdk';
import { StellarWalletsKit } from '@creit.tech/stellar-wallets-kit/sdk';
import { defaultModules } from '@creit.tech/stellar-wallets-kit/modules/utils';

const { rpc, TransactionBuilder, Networks, Operation, Address, scValToNative } = S;
const server = new rpc.Server('https://soroban-testnet.stellar.org');
const $ = (id) => document.getElementById(id);
const usdc = (x) => (Number(BigInt(x)) / 1e7).toLocaleString(undefined, { maximumFractionDigits: 2 });
const day = (t) => (Number(t) ? new Date(Number(t) * 1000).toISOString().slice(0, 10) : '-');
let IC, EP, reader, wallet;
const q0 = new URLSearchParams(location.search);

async function view(fn, args, contract = IC) {
  const t = new TransactionBuilder(reader, { fee: '100', networkPassphrase: Networks.TESTNET })
    .addOperation(Operation.invokeContractFunction({ contract, function: fn, args })).setTimeout(60).build();
  const sim = await server.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) throw new Error(sim.error);
  return scValToNative(sim.result.retval);
}
const A = (a) => Address.fromString(a).toScVal();

async function show(shop, sup) {
  $('out').textContent = 'Reading the chain…';
  try {
    const cfg = await view('get_config', [A(shop)]);
    const bills = [];
    for (let id = 1; id < Number(cfg.next_id); id++) {
      const i = await view('get_invoice', [A(shop), S.xdr.ScVal.scvU32(id)]);
      if (i.supplier === sup) bills.push({ ...i, status: Array.isArray(i.status) ? i.status[0] : i.status });
    }
    const r = await view('credit_record', [A(shop), A(sup)]);
    // What a lender could fund today: bills the stock app counted in, unpaid, not yet due.
    const fin = await view('financeable_invoices', [A(shop), A(sup)]);
    const billed = bills.reduce((a, b) => a + BigInt(b.amount), 0n);
    const arrived = bills.reduce((a, b) => a + BigInt(b.received), 0n);
    $('out').innerHTML = `
      <div class="cards">
        <div class="card"><b>${bills.length}</b><span>bills</span></div>
        <div class="card"><b>${usdc(billed)}</b><span>USDC billed</span></div>
        <div class="card"><b>${usdc(arrived)}</b><span>USDC of stock counted in</span></div>
        <div class="card"><b id="paid">${usdc(r.paid_total)}</b><span>USDC paid so far</span></div>
        <div class="card"><b>${usdc(r.owed)}</b><span>USDC still owed</span></div>
        <div class="card"><b>${r.on_time} / ${r.settled}</b><span>bills settled on time</span></div>
        <div class="card"><b id="fin">${usdc(fin.unpaid_total)}</b><span>USDC a lender could fund today (${fin.invoices.length} stock-checked bill${fin.invoices.length === 1 ? '' : 's'})</span></div>
      </div>
      <table><thead><tr><th>Bill</th><th>Order</th><th>Billed</th><th>Counted in</th><th>Paid</th><th>Due</th><th>Status</th></tr></thead><tbody>
      ${bills.map((b) => `<tr><td>#${b.id}</td><td>#${b.order}</td><td>${usdc(b.amount)}</td><td>${usdc(b.received)}</td><td>${usdc(b.paid)}</td><td>${day(b.due)}</td><td class="${b.status}">${b.status}</td></tr>`).join('') || '<tr><td colspan="7">No bills from this supplier yet.</td></tr>'}
      </tbody></table>
      <p class="muted">Shop <a href="https://stellar.expert/explorer/testnet/contract/${shop}" target="_blank" rel="noopener">${shop.slice(0, 10)}…</a>, supplier <a href="https://stellar.expert/explorer/testnet/account/${sup}" target="_blank" rel="noopener">${sup.slice(0, 10)}…</a>, invoice contract <a href="https://stellar.expert/explorer/testnet/contract/${IC}" target="_blank" rel="noopener">${IC.slice(0, 10)}…</a>.</p>`;
    window.__shown = true;
    window.__last = { shop, sup, bills, fin };
    if (wallet === sup) await walletActions(shop, sup, bills, fin);
  } catch (e) {
    $('out').textContent = 'Could not read that record: ' + String(e.message ?? e).slice(0, 200);
    window.__shown = 'error';
  }
}

// ---------- the supplier's own wallet ----------
const u32 = (n) => S.xdr.ScVal.scvU32(Number(n));
const i128 = (n) => S.nativeToScVal(BigInt(n), { type: 'i128' });
const u64 = (n) => S.nativeToScVal(BigInt(n), { type: 'u64' });
const str = (x) => S.nativeToScVal(x, { type: 'string' });
const say = (t) => { $('wout').textContent = t; };

// Builds a call with the supplier as the source, has their wallet sign it, sends it.
async function signed(contract, fn, args) {
  const src = await server.getAccount(wallet);
  const t = new TransactionBuilder(src, { fee: '1000000', networkPassphrase: Networks.TESTNET })
    .addOperation(Operation.invokeContractFunction({ contract, function: fn, args })).setTimeout(300).build();
  const sim = await server.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) {
    const m = /Error\(Contract, #(\d+)\)/.exec(sim.error);
    throw new Error(m ? `the shop's rules refused it (error ${m[1]})` : sim.error.slice(0, 200));
  }
  const ready = rpc.assembleTransaction(t, sim).build();
  const { signedTxXdr } = await StellarWalletsKit.signTransaction(ready.toXDR(), { networkPassphrase: Networks.TESTNET, address: wallet });
  const sent = await server.sendTransaction(TransactionBuilder.fromXDR(signedTxXdr, Networks.TESTNET));
  if (sent.status === 'ERROR') throw new Error('the network refused it');
  for (let i = 0; i < 60; i++) {
    const got = await server.getTransaction(sent.hash);
    if (got.status === 'SUCCESS') return { hash: sent.hash, value: got.returnValue ? scValToNative(got.returnValue) : undefined };
    if (got.status === 'FAILED') throw new Error('the transaction failed');
    await new Promise((r) => setTimeout(r, 2000));
  }
  throw new Error('timed out');
}
const txLink = (h) => `https://stellar.expert/explorer/testnet/tx/${h}`;

async function walletActions(shop, sup, bills, fin) {
  const box = $('wact');
  const cfg = await view('get_config', [A(shop)]);
  const orders = [];
  for (let id = 1; id < Number(cfg.next_order_id); id++) {
    const o = await view('get_order', [A(shop), u32(id)]);
    if (o.supplier === sup && o.open && BigInt(o.invoiced) < BigInt(o.amount)) orders.push(o);
  }
  const advanced = new Set();
  if (EP) for (const b of fin.invoices) { if (await view('get_advance', [A(shop), u32(b.id)], EP)) advanced.add(Number(b.id)); }
  const cfgEP = EP ? await view('get_config', [], EP) : null;
  const pct = cfgEP ? Number(cfgEP.discount_bps) / 100 : 0;
  box.innerHTML = `
    <h2>Your open orders from this shop</h2>
    ${orders.map((o) => `<div class="row">Order #${o.id}, ${usdc(BigInt(o.amount) - BigInt(o.invoiced))} USDC left: ${o.memo}
      <input id="amt${o.id}" inputmode="decimal" placeholder="USDC delivered" value="${usdc(BigInt(o.amount) - BigInt(o.invoiced)).replace(/,/g, '')}">
      <button id="bill${o.id}" data-order="${o.id}">Bill this order</button></div>`).join('') || '<p class="muted">No open orders for you.</p>'}
    <h2>Get paid now</h2>
    ${EP ? (fin.invoices.filter((b) => !advanced.has(Number(b.id))).map((b) => `<div class="row">Bill #${b.id}: ${usdc(BigInt(b.payable) - BigInt(b.paid))} USDC, counted in by the shop's stock app, due ${day(b.due)}
      <button id="adv${b.id}" data-bill="${b.id}">Get ${usdc((BigInt(b.payable) - BigInt(b.paid)) * BigInt(10000 - Number(cfgEP.discount_bps)) / 10000n)} USDC now (${pct}% off)</button></div>`).join('') || '<p class="muted">No stock-checked bills to sell right now.</p>') : '<p class="muted">Early pay is not set up for this page.</p>'}
    <p class="muted">Early pay borrows from a <a href="https://www.blend.capital/" target="_blank" rel="noopener">Blend</a> lending pool. Once you sell a bill, the shop pays it to the lender, never to you.</p>`;
  for (const o of orders) $('bill' + o.id).onclick = async () => {
    const amount = BigInt(Math.round(Number($('amt' + o.id).value) * 1e7));
    say(`Asking your wallet to sign bill for order #${o.id}…`);
    try {
      const due = BigInt(Math.floor(Date.now() / 1000) + 30 * 86400);
      const r = await signed(IC, 'record_invoice', [A(shop), A(sup), u32(o.id), i128(amount), u64(due), str(o.memo)]);
      $('wout').innerHTML = `Bill #${r.value} recorded with your signature: <a href="${txLink(r.hash)}" target="_blank" rel="noopener">transaction</a>. The shop's stock app confirms it when the goods are counted in.`;
      window.__billTx = r.hash;
      window.__billed = Number(r.value);
      show(shop, sup);
    } catch (e) { say('Could not bill: ' + (e.message ?? e)); window.__billed = 'error'; }
  };
  if (EP) for (const b of fin.invoices) {
    const btn = $('adv' + b.id);
    if (!btn) continue;
    btn.onclick = async () => {
      say(`Asking your wallet to sign the sale of bill #${b.id}…`);
      try {
        const r = await signed(EP, 'advance', [A(shop), u32(b.id)]);
        $('wout').innerHTML = `Paid ${usdc(r.value)} USDC now for bill #${b.id}, from Blend: <a href="${txLink(r.hash)}" target="_blank" rel="noopener">transaction</a>.`;
        window.__advTx = r.hash;
        window.__advanced = Number(r.value);
        show(shop, sup);
      } catch (e) { say('Could not get paid early: ' + (e.message ?? e)); window.__advanced = 'error'; }
    };
  }
}

async function connect() {
  try {
    if (window.__walletId) {
      // A test wallet a test harness registered before the page loaded.
      StellarWalletsKit.setWallet(window.__walletId);
      ({ address: wallet } = await StellarWalletsKit.fetchAddress());
    } else {
      ({ address: wallet } = await StellarWalletsKit.authModal());
    }
    $('wst').textContent = `Connected: ${wallet.slice(0, 6)}…${wallet.slice(-6)}`;
    $('sup').value = wallet;
    if ($('shop').value.trim()) await show($('shop').value.trim(), wallet);
    else say('Enter the shop account above, then press Show record.');
    window.__connected = wallet;
  } catch (e) { $('wst').textContent = 'Wallet not connected: ' + String(e?.message ?? e).slice(0, 120); }
}

(async () => {
  StellarWalletsKit.init({ modules: [...defaultModules(), ...(window.__extraWalletModules ?? [])] });
  $('connect').onclick = connect;
  const dep = await (await fetch('./testnet.json')).json();
  IC = dep.contracts.invoice_credit.contract_id;
  try { EP = q0.get('ep') || (await (await fetch('./early-pay.json')).json()).early_pay.id; } catch { EP = q0.get('ep') || null; }
  reader = await server.getAccount(dep.deployer);
  try {
    const run = await (await fetch('./testnet-demo.json')).json();
    const w = run.sample_week;
    if (w) for (const [name, g] of Object.entries(w.suppliers)) {
      const o = document.createElement('option'); o.value = `${w.shop_account.id}|${g}`; o.textContent = `${name} (sample shop)`; $('pick').appendChild(o);
    }
  } catch {}
  $('pick').onchange = () => { const [s, g] = $('pick').value.split('|'); if (s) { $('shop').value = s; $('sup').value = g; show(s, g); } };
  $('f').onsubmit = (e) => { e.preventDefault(); show($('shop').value.trim(), $('sup').value.trim()); };
  const q = new URLSearchParams(location.search);
  if (q.get('shop') && q.get('supplier')) { $('shop').value = q.get('shop'); $('sup').value = q.get('supplier'); show(q.get('shop'), q.get('supplier')); }
  window.__ready = true;
})();
