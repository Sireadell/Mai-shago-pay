// Builds judge.html: Mai Shago Pay in three minutes. Static HTML made at build
// time from the results the GitHub Actions saved in deployments/, so every
// number on the page is the one a run recorded, with a link to its transaction.
import fs from 'node:fs';
import path from 'node:path';

const REPO = 'https://github.com/Sireadell/Mai-shago-pay';
const esc = (t) => String(t).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const ngn = (n) => '₦' + Math.round(n).toLocaleString('en-NG');
const usdc = (n) => (Math.round(n * 100) / 100).toLocaleString('en-US', { maximumFractionDigits: 2 });

export function judgeHtml(ROOT) {
  const load = (f) => { const p = path.join(ROOT, 'deployments', f); return fs.existsSync(p) ? JSON.parse(fs.readFileSync(p, 'utf8')) : null; };
  const replay = load('real-replay.json'), demo = load('testnet-demo.json'), ep = load('early-pay.json');
  const gc = load('guard-compare.json');
  const xr = load('x402-reader.json'), nt = load('naira-testnet.json'), dep = load('testnet.json'), reg = load('registry-testnet.json');
  const enforceLine = (() => {
    const src = fs.readFileSync(path.join(ROOT, 'contracts/invoice-credit/src/lib.rs'), 'utf8').split('\n');
    return src.findIndex((l) => l.startsWith('    fn enforce(')) + 1;
  })();
  const tests = ['invoice-credit', 'early-pay', 'naira-price', 'shop-account', 'supplier-allowlist', 'spending-cap', 'ed25519-verifier', 'webauthn-verifier', 'test-price-feed']
    .map((c) => path.join(ROOT, 'contracts', c, 'src'))
    .filter((d) => fs.existsSync(d))
    .flatMap((d) => fs.readdirSync(d).map((f) => fs.readFileSync(path.join(d, f), 'utf8')))
    .reduce((n, s) => n + (s.match(/#\[test\]/g) || []).length, 0);
  const props = ['invoice-credit', 'early-pay', 'naira-price']
    .map((c) => fs.readFileSync(path.join(ROOT, 'contracts', c, 'src', 'test.rs'), 'utf8'))
    .reduce((n, s) => n + (s.match(/#\[test\]\s*fn property_/g) || []).length, 0);

  const cards = [];
  const card = (title, big, line, links) => cards.push(`<li><h3>${esc(title)}</h3><p class="big">${big}</p><p>${line}</p><p class="links">${links.join(' · ')}</p></li>`);
  const a = (href, text) => `<a href="${esc(href)}">${esc(text)}</a>`;
  if (gc) {
    const n = (x) => '₦' + Math.round(x).toLocaleString('en-NG');
    card('Against the usual guards', `Cap: ${gc.cap.fakes_paid} of 12 fakes paid · Mai Shago Pay: ${gc.mai_shago_pay.fakes_paid}`,
      `The same shop, the same 12 fake bills and the same tricked agent. A spending cap alone paid all ${gc.cap.fakes_paid} (${n(gc.cap.lost_ngn)}). A cap plus approved suppliers still paid ${gc.cap_allowlist.fakes_paid} (${n(gc.cap_allowlist.lost_ngn)}).`,
      [a('./proof.html#s13', 'every fake the weaker guards paid')]);
  }
  if (replay) {
    const s = replay.summary;
    card("A real shop's bills", `${s.restocks_paid} of ${s.restocks_replayed} paid · ${s.fake_bills_refused} of ${s.fake_bills} fakes refused`,
      `A provision store in Bauchi, Nigeria: ${s.restocks_replayed} restocks from its stock app, ${ngn(s.total_ngn)} in all, replayed with fake bills mixed in. The attacker got ${s.attacker_got_usdc} USDC.`,
      [a('./proof.html#s8', 'every bill, with its transaction')]);
  }
  if (demo?.tricked_agent) {
    const t = demo.tricked_agent, n = t.attacks.length, refused = t.attacks.filter((x) => x.result === 'refused').length;
    card('A tricked agent', `${refused} of ${n} attacks refused`,
      'Fake "new bank account" messages, inflated and repeated bills: the agent signs the payment and the shop account still says no.',
      [a('./proof.html#s3', 'each attack'), a(t.honest_payment, 'the honest payment that went through')]);
  }
  if (ep) {
    const s = ep.summary;
    card('Paid early, from Blend', `${s.bills_advanced} bills paid early · Blend ${s.blend_repaid ? 'repaid' : 'not repaid'}`,
      `Suppliers sold stock-checked bills and got ${usdc(s.advanced_test_usdc)} test USDC at once, borrowed from Blend's own testnet pool. ${s.tricks_refused} of ${s.tricks} tricks refused.`,
      [a('./proof.html#s9', 'the loans and repayments')]);
  }
  if (nt) {
    const r = nt.restock;
    card("Naira, at Reflector's rate", `${ngn(r.ordered_ngn)} billed · ${ngn(r.arrived_ngn)} arrived · ${usdc(r.paid_usdc)} USDC paid`,
      `${esc(r.item)} at Reflector's live NGN price (about ${ngn(nt.reflector_mainnet.ngn_per_usd)} per dollar). Paying the full bill was refused, and so was an order on a stale price.`,
      [a('./proof.html#s12', 'the naira run'), a(r.paid_tx, 'the payment')]);
  }
  if (xr) {
    const s = xr.summary;
    card('The agent pays its own costs, x402', `${s.reads_paid} bill reads paid · ${s.tricks_refused} of ${s.tricks} tricks refused`,
      'Mai Shago pays a bill-reading service per read from a separate budget that can pay only the reader.',
      [a('./proof.html#s10', 'each read')]);
  }
  if (dep) {
    const n = Object.keys(dep.contracts ?? {}).length || 5;
    card('The code on chain is this code', `${n} contracts, checked every day`,
      `A daily GitHub Action builds this repo and compares each testnet contract's code with it${reg ? `, and with the Stellar Registry's published ${esc(reg.version)}` : ''}.`,
      [a(`${REPO}/actions/workflows/verify.yml`, 'the daily check')]);
  }

  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<link rel="icon" href="data:,">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Mai Shago Pay in 3 minutes</title>
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Manrope:wght@400;600;800&display=swap">
<style>
/*BASE*/
  h2{margin:40px 0 14px}
  h2 span{color:var(--mute);font-weight:400}
  ul.cards{list-style:none;padding:0;margin:0;display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:14px}
  ul.cards li{background:var(--card);border-radius:24px;padding:24px}
  ul.cards li:first-child{background:var(--ink);color:#fff;grid-column:1/-1}
  ul.cards li:first-child a{color:var(--lime)}
  ul.cards li:first-child h3{color:#a9b0ac}
  ul.cards li:first-child .big{color:var(--lime);font-size:clamp(26px,3.6vw,40px)}
  ul.cards li:nth-child(2){background:var(--lime)}
  ul.cards li:nth-child(2) h3{color:var(--ink)}
  ul.cards h3{font-size:14px;color:var(--mute);margin:0 0 8px}
  .big{font-size:23px;line-height:1.2;font-weight:800;letter-spacing:-.02em;margin:0 0 10px}
  ul.cards p{margin-top:0;font-size:14px}
  .step{background:var(--card);border-radius:24px;padding:24px}
  .step p{margin:0 0 10px}
</style>
</head>
<body>
<header class="top"><a class="brand" href="./">Mai Shago Pay</a><nav><a href="./">Try it</a><a href="./judge.html">Judge in 3 minutes</a><a href="./proof.html">Proof</a><a href="./supplier.html">Suppliers</a><a href="./threat.html">Threat model</a><a href="https://github.com/Sireadell/Mai-shago-pay">Code</a></nav></header>
<main>
  <h1>Mai Shago Pay in 3 minutes</h1>
  <p class="lead">An agent can pay your suppliers, but only for goods that actually arrived. The shop's own Stellar smart account enforces it, so a tricked agent still can't overpay. Everything below ran on Stellar testnet, and every number links to its transactions.</p>

  <h2>1. See what it stopped <span>(1 minute)</span></h2>
  <ul class="cards">
    ${cards.join('\n    ')}
  </ul>

  <h2>2. Try it yourself <span>(1 minute)</span></h2>
  <div class="step">
    <p>Open a shop with your own phone or laptop passkey, short-deliver it some rice, and watch the agent try to pay. No wallet, no seed phrase, no XLM.</p>
    <p><a class="btn" href="./">Open the live page</a> &nbsp; or see the <a href="./supplier.html">supplier's side</a>, where a supplier bills and sells a bill for early pay from their own wallet.</p>
  </div>

  <h2>3. Read the rule <span>(1 minute)</span></h2>
  <div class="step">
    <p>The whole idea is one policy check: the agent may pay a supplier only up to what is invoiced, counted in and still unpaid. It is <a href="${REPO}/blob/main/contracts/invoice-credit/src/lib.rs#L${enforceLine}"><code>enforce</code> in <code>contracts/invoice-credit</code></a>.</p>
    <p>${tests} contract tests, ${props} of them property tests that check random runs against a plain model: the invoice books, early pay from Blend, and naira bills while the price moves. CI runs them on every push and thousands more every night.</p>
    <p>Run every step yourself with <code>./run-demo.sh</code> (Node only, fresh testnet keys), or check the deployed code with <code>./verify.sh</code>.</p>
  </div>

  <footer><a href="./proof.html">Full proof</a> (every step, with transactions) · <a href="./threat.html">Threat model</a> · <a href="${REPO}">Source on GitHub</a></footer>
</main>
</body>
</html>
`;
}
