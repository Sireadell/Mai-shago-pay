// Supplier record: read-only view of one shop's bills with one supplier, from Stellar testnet.
import * as S from '@stellar/stellar-sdk';

const { rpc, TransactionBuilder, Networks, Operation, Address, scValToNative } = S;
const server = new rpc.Server('https://soroban-testnet.stellar.org');
const $ = (id) => document.getElementById(id);
const usdc = (x) => (Number(BigInt(x)) / 1e7).toLocaleString(undefined, { maximumFractionDigits: 2 });
const day = (t) => (Number(t) ? new Date(Number(t) * 1000).toISOString().slice(0, 10) : '-');
let IC, reader;

async function view(fn, args) {
  const t = new TransactionBuilder(reader, { fee: '100', networkPassphrase: Networks.TESTNET })
    .addOperation(Operation.invokeContractFunction({ contract: IC, function: fn, args })).setTimeout(60).build();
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
  } catch (e) {
    $('out').textContent = 'Could not read that record: ' + String(e.message ?? e).slice(0, 200);
    window.__shown = 'error';
  }
}

(async () => {
  const dep = await (await fetch('./testnet.json')).json();
  IC = dep.contracts.invoice_credit.contract_id;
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
