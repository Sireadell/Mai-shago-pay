// Opens the live page in headless Chrome with a virtual passkey (the kind Chrome
// uses for testing WebAuthn) and clicks through every step against Stellar testnet.
// Usage: node test/live.mjs <site-dir>
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import puppeteer from 'puppeteer-core';

const SITE = path.resolve(process.argv[2] || '_site');
const TYPES = { '.html': 'text/html', '.mjs': 'text/javascript', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm', '.md': 'text/markdown' };
const srv = http.createServer((req, res) => {
  const p = path.join(SITE, decodeURIComponent(new URL(req.url, 'http://x').pathname).replace(/\/$/, '/index.html'));
  if (!p.startsWith(SITE) || !fs.existsSync(p)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': TYPES[path.extname(p)] ?? 'application/octet-stream' });
  fs.createReadStream(p).pipe(res);
}).listen(0);
const port = srv.address().port;

const browser = await puppeteer.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', headless: true, args: ['--no-sandbox'] });
const page = await browser.newPage();
page.on('console', (m) => console.log('page:', m.text()));
page.on('pageerror', (e) => console.log('page error:', e.message));
const cdp = await page.createCDPSession();
await cdp.send('WebAuthn.enable');
await cdp.send('WebAuthn.addVirtualAuthenticator', { options: { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true } });

await page.goto(`http://localhost:${port}/`, { waitUntil: 'load' });
await page.waitForFunction(() => window.__ready === true, { timeout: 60000 });

const text = (id) => page.$eval('#' + id, (e) => e.innerText);
async function click(btn, out, doneWhen, timeout = 600000) {
  await page.waitForFunction((b) => !document.getElementById(b).disabled, { timeout: 60000 }, btn);
  await page.click('#' + btn);
  await page.waitForFunction((o, d) => { const t = document.getElementById(o).innerText; return t.includes(d) || t.includes('Something went wrong'); }, { timeout, polling: 1000 }, out, doneWhen);
  const t = await text(out);
  console.log(`--- ${btn}\n${t}`);
  if (t.includes('Something went wrong')) throw new Error(`${btn} failed`);
  return t;
}
const results = {};
try {
  await click('b1', 'o1', 'Passkey made');
  await click('b2', 'o2', 'Your shop is open');
  await click('b3', 'o3', 'Approved with your passkey');
  await click('b4', 'o4', 'stock app counted');
  const t5 = await click('b5', 'o5', 'Reload to try again');
  const need = [
    /full 50 USDC bill: refused, that is more than you owe/,
    // Whichever of the shop's policies runs first refuses it; both reasons are true for a stranger.
    /stranger 10 USDC: refused, (that address is not one of your approved suppliers|that is more than you owe for stock that arrived)/,
    /30 USDC that arrived: paid/,
  ];
  for (const re of need) if (!re.test(t5)) throw new Error('step 5 did not show: ' + re);
  results.shop = await page.$eval('#o2 a', (a) => a.href);
  // The supplier record for the shop we just made.
  const st = await page.evaluate(() => window.__st);
  await page.goto(`http://localhost:${port}/supplier.html?shop=${st.shop}&supplier=${st.supplier}`, { waitUntil: 'load' });
  await page.waitForFunction(() => window.__shown, { timeout: 120000 });
  const rec = await text('out');
  console.log('--- supplier record\n' + rec);
  if (!/30\s*\n?\s*USDC paid so far/.test(rec) || !/Confirmed|Settled/.test(rec)) throw new Error('supplier record wrong');
  if (!/USDC a lender could fund today/.test(rec)) throw new Error("financeable line missing");
  results.ok = true;
  console.log('LIVE PAGE OK', results.shop);
} finally {
  fs.writeFileSync(path.join(SITE, 'live-test.json'), JSON.stringify({ ran_at: new Date().toISOString(), ...results }, null, 2));
  await browser.close();
  srv.close();
}
