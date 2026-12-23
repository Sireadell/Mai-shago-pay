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
for (const f of ['index.html', 'supplier.html']) fs.copyFileSync(path.join(HERE, f), path.join(OUT, f));
for (const f of ['testnet.json', 'shop_account.wasm', 'testnet-demo.json', 'early-pay.json']) {
  const src = path.join(ROOT, 'deployments', f);
  if (fs.existsSync(src)) fs.copyFileSync(src, path.join(OUT, f));
}
// Static proof page: the generated PROOF.md as plain HTML, no scripts.
const { mdToHtml } = await import('./md.mjs');
const proofMd = fs.readFileSync(path.join(ROOT, 'PROOF.md'), 'utf8');
fs.writeFileSync(path.join(OUT, 'proof.html'),
  fs.readFileSync(path.join(HERE, 'proof.template.html'), 'utf8').replace('<!--PROOF-->', mdToHtml(proofMd)));
const threatMd = fs.readFileSync(path.join(ROOT, 'THREAT_MODEL.md'), 'utf8');
fs.writeFileSync(path.join(OUT, 'threat.html'),
  fs.readFileSync(path.join(HERE, 'proof.template.html'), 'utf8')
    .replace('<title>Mai Shago Pay: proof on Stellar testnet</title>', '<title>Mai Shago Pay: threat model</title>')
    .replace('<!--PROOF-->', mdToHtml(threatMd)));
const { judgeHtml } = await import('./judge.mjs');
fs.writeFileSync(path.join(OUT, 'judge.html'), judgeHtml(ROOT));
fs.writeFileSync(path.join(OUT, '.nojekyll'), '');
console.log('built', fs.readdirSync(OUT).join(', '));
