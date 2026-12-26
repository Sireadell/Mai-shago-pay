// Builds the live page into ../_site: bundles the page scripts for the browser and
// copies in the contract list and the shop account wasm.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '..');
const OUT = path.join(ROOT, '_site');
fs.mkdirSync(OUT, { recursive: true });
await build({
  entryPoints: { app: path.join(HERE, 'app.mjs'), supplier: path.join(HERE, 'supplier.mjs') },
  bundle: true, format: 'esm', platform: 'browser', target: 'es2022', minify: true, outdir: OUT,
  define: { global: 'globalThis' },
  inject: [path.join(HERE, 'buffer-shim.mjs')],
});
// Shared look, inlined so every page stays a single file.
const base = fs.readFileSync(path.join(HERE, 'base.css'), 'utf8');
const styled = (html) => html.replace('/*BASE*/', () => base);
// The front page's numbers come from the saved runs, like the judge page's.
const saved = (f) => JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments', f), 'utf8'));
const replay = saved('real-replay.json').summary, guard = saved('guard-compare.json');
const nums = {
  paid: replay.restocks_paid, restocks: replay.restocks_replayed, fakes: replay.fake_bills,
  total: '\u20a6' + Math.round(replay.total_ngn).toLocaleString('en-NG'),
  cap: guard.cap.fakes_paid, list: guard.cap_allowlist.fakes_paid, us: guard.mai_shago_pay.fakes_paid,
  capw: (100 * guard.cap.fakes_paid / replay.fake_bills).toFixed(1),
  listw: (100 * guard.cap_allowlist.fakes_paid / replay.fake_bills).toFixed(1),
};
for (const f of ['index.html', 'supplier.html']) {
  const html = fs.readFileSync(path.join(HERE, f), 'utf8').replace(/\{\{(\w+)\}\}/g, (_, k) => String(nums[k]));
  fs.writeFileSync(path.join(OUT, f), styled(html));
}
for (const f of ['testnet.json', 'shop_account.wasm', 'testnet-demo.json', 'early-pay.json']) {
  const src = path.join(ROOT, 'deployments', f);
  if (fs.existsSync(src)) fs.copyFileSync(src, path.join(OUT, f));
}
// Static proof page: the generated PROOF.md as plain HTML, no scripts.
const { mdToHtml } = await import('./md.mjs');
const page = styled(fs.readFileSync(path.join(HERE, 'proof.template.html'), 'utf8'));
const proofMd = fs.readFileSync(path.join(ROOT, 'PROOF.md'), 'utf8');
fs.writeFileSync(path.join(OUT, 'proof.html'),
  page.replace('<!--PROOF-->', mdToHtml(proofMd)));
const threatMd = fs.readFileSync(path.join(ROOT, 'THREAT_MODEL.md'), 'utf8');
fs.writeFileSync(path.join(OUT, 'threat.html'),
  page
    .replace('<title>Mai Shago Pay: proof on Stellar testnet</title>', '<title>Mai Shago Pay: threat model</title>')
    .replace('<!--PROOF-->', mdToHtml(threatMd)));
const { judgeHtml } = await import('./judge.mjs');
fs.writeFileSync(path.join(OUT, 'judge.html'), styled(judgeHtml(ROOT)));
fs.writeFileSync(path.join(OUT, '.nojekyll'), '');
console.log('built', fs.readdirSync(OUT).join(', '));
