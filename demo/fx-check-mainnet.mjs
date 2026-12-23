// Checks whether Reflector's fiat oracle on Stellar mainnet has a live NGN
// price, and lists what it does have. Read-only: simulates calls, sends
// nothing, needs no account. Writes deployments/fx-check-mainnet.json.
import fs from 'node:fs';
import * as S from '@stellar/stellar-sdk';
const { rpc, Keypair, TransactionBuilder, Networks, Contract, xdr, scValToNative, Account } = S;
// Reflector's fiat oracle on mainnet (reflector.network docs).
const FX = process.env.REFLECTOR_FIAT || 'CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC';
// Public mainnet RPC providers; the first that answers is used.
const RPCS = (process.env.MAINNET_RPC || 'https://mainnet.sorobanrpc.com,https://soroban-rpc.mainnet.stellar.gateway.fm,https://rpc.lightsail.network').split(',');
let server, used;
for (const url of RPCS) {
  try {
    const s = new rpc.Server(url);
    await s.getLatestLedger();
    server = s; used = url; break;
  } catch (e) { console.log('no answer from', url, String(e?.message ?? e).slice(0, 120)); }
}
if (!server) throw new Error('no mainnet RPC answered');
const acct = new Account(Keypair.random().publicKey(), '0');
async function read(fn, ...args) {
  const tx = new TransactionBuilder(acct, { fee: '100', networkPassphrase: Networks.PUBLIC })
    .addOperation(new Contract(FX).call(fn, ...args)).setTimeout(30).build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) return { error: sim.error.slice(0, 300) };
  return scValToNative(sim.result.retval);
}
const other = (s) => xdr.ScVal.scvVec([xdr.ScVal.scvSymbol('Other'), xdr.ScVal.scvSymbol(s)]);
const assets = await read('assets');
const names = Array.isArray(assets) ? assets.map((a) => (Array.isArray(a) ? String(a[1]) : JSON.stringify(a))) : assets;
const decimals = await read('decimals');
const ngn = await read('lastprice', other('NGN'));
const now = Math.floor(Date.now() / 1000);
const out = {
  checked_at: new Date().toISOString(),
  network: 'mainnet',
  rpc: used,
  contract: FX,
  assets: names,
  ngn_listed: Array.isArray(names) && names.includes('NGN'),
  ngn_lastprice: ngn && ngn.price !== undefined ? { price: String(ngn.price), timestamp: Number(ngn.timestamp), age_seconds: now - Number(ngn.timestamp) } : ngn,
  decimals: typeof decimals === 'number' ? decimals : String(decimals),
};
out.ngn_live = !!(out.ngn_lastprice && out.ngn_lastprice.age_seconds !== undefined && out.ngn_lastprice.age_seconds < 3600);
fs.mkdirSync('../deployments', { recursive: true });
fs.writeFileSync('../deployments/fx-check-mainnet.json', JSON.stringify(out, null, 2) + '\n');
console.log(JSON.stringify(out, null, 2));
