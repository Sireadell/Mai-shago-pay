// Drives the supplier page with a test wallet, the way a supplier would with
// Varial or xBull: connects, then bills an order or sells a bill for early pay.
// The test wallet is a Stellar Wallets Kit module the harness registers before
// the page loads; it signs in Node with a throwaway testnet key, so the page
// code is the same code a real wallet uses.
// Usage: node test/wallet.mjs <site-dir> <shop> <supplier-secret> <early-pay-id> bill <order> <usdc>
//        node test/wallet.mjs <site-dir> <shop> <supplier-secret> <early-pay-id> advance <bill>
// Prints one JSON line with the result.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import puppeteer from 'puppeteer-core';
import { Keypair, TransactionBuilder, Networks } from '@stellar/stellar-sdk';

const [siteArg, shop, secret, ep, action, a1, a2] = process.argv.slice(2);
const SITE = path.resolve(siteArg);
const kp = Keypair.fromSecret(secret);
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm' };
const srv = http.createServer((req, res) => {
  const p = path.join(SITE, decodeURIComponent(new URL(req.url, 'http://x').pathname).replace(/\/$/, '/index.html'));
  if (!p.startsWith(SITE) || !fs.existsSync(p)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': TYPES[path.extname(p)] ?? 'application/octet-stream' });
  fs.createReadStream(p).pipe(res);
}).listen(0);
const port = srv.address().port;
const browser = await puppeteer.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', headless: true, args: ['--no-sandbox'] });
const out = { action };
try {
  const page = await browser.newPage();
  page.on('console', (m) => console.error('page:', m.text()));
  page.on('pageerror', (e) => console.error('page error:', e.message));
  let signed = 0;
  await page.exposeFunction('__signTx', (xdr) => {
    const t = TransactionBuilder.fromXDR(xdr, Networks.TESTNET);
    t.sign(kp);
    signed += 1;
    return t.toXDR();
  });
  await page.evaluateOnNewDocument((pub) => {
    window.__walletId = 'test-wallet';
    window.__extraWalletModules = [{
      moduleType: 'HOT_WALLET', productId: 'test-wallet', productName: 'Test wallet', productUrl: 'https://stellar.org', productIcon: '',
      isAvailable: async () => true,
      getAddress: async () => ({ address: pub }),
      getNetwork: async () => ({ network: 'TESTNET', networkPassphrase: 'Test SDF Network ; September 2015' }),
      signTransaction: async (xdr) => ({ signedTxXdr: await window.__signTx(xdr), signerAddress: pub }),
      signAuthEntry: async () => { throw new Error('not used'); },
      signMessage: async () => { throw new Error('not used'); },
    }];
  }, kp.publicKey());
  await page.goto(`http://localhost:${port}/supplier.html?shop=${shop}&supplier=${kp.publicKey()}&ep=${ep}`, { waitUntil: 'load' });
  await page.waitForFunction(() => window.__ready === true && window.__shown, { timeout: 120000 });
  await page.click('#connect');
  await page.waitForFunction(() => window.__connected, { timeout: 60000 });
  if (action === 'bill') {
    const btn = `#bill${a1}`;
    await page.waitForSelector(btn, { timeout: 120000 });
    await page.$eval(`#amt${a1}`, (el, v) => { el.value = v; }, a2);
    await page.click(btn);
    await page.waitForFunction(() => window.__billed !== undefined, { timeout: 300000 });
    out.bill = await page.evaluate(() => window.__billed);
    out.tx = await page.evaluate(() => window.__billTx);
  } else if (action === 'advance') {
    const btn = `#adv${a1}`;
    await page.waitForSelector(btn, { timeout: 120000 });
    out.button = await page.$eval(btn, (b) => b.innerText);
    await page.click(btn);
    await page.waitForFunction(() => window.__advanced !== undefined, { timeout: 300000 });
    out.advanced = await page.evaluate(() => window.__advanced);
    out.tx = await page.evaluate(() => window.__advTx);
  }
  out.message = await page.$eval('#wout', (e) => e.innerText);
  out.signed_by_wallet = signed;
  out.ok = !String(out.bill ?? out.advanced).includes('error') && signed > 0;
} catch (e) {
  out.ok = false;
  out.error = String(e?.message ?? e);
} finally {
  console.log(JSON.stringify(out));
  await browser.close();
  srv.close();
}
