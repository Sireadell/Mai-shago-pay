// Checks whether Reflector's fiat oracle on testnet has a live NGN price.
// Read-only: simulates calls, sends nothing. Writes deployments/fx-check.json.
import fs from 'node:fs';
import * as S from '@stellar/stellar-sdk';
const { rpc, Keypair, TransactionBuilder, Networks, Contract, xdr, scValToNative } = S;
const server = new rpc.Server(process.env.RPC_URL || 'https://soroban-testnet.stellar.org');
const FX = 'CCSSOHTBL3LEWUCBBEB5NJFC2OKFRC74OWEIJIZLRJBGAAU4VMU5NV4W';
const kp = Keypair.random();
await fetch(`https://friendbot.stellar.org/?addr=${kp.publicKey()}`);
const acct = await server.getAccount(kp.publicKey());
async function read(fn, ...args) {
  const tx = new TransactionBuilder(acct, { fee: '100', networkPassphrase: Networks.TESTNET })
    .addOperation(new Contract(FX).call(fn, ...args)).setTimeout(30).build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) return { error: sim.error };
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
  contract: FX,
  assets: names,
  ngn_listed: Array.isArray(names) && names.includes('NGN'),
  ngn_lastprice: ngn && ngn.price !== undefined ? { price: String(ngn.price), timestamp: Number(ngn.timestamp), age_seconds: now - Number(ngn.timestamp) } : ngn,
  decimals: typeof decimals === 'number' ? decimals : String(decimals),
};
out.ngn_live = !!(out.ngn_lastprice && out.ngn_lastprice.age_seconds !== undefined && out.ngn_lastprice.age_seconds < 3600);
fs.mkdirSync('../deployments', { recursive: true });
fs.writeFileSync('../deployments/fx-check.json', JSON.stringify(out, null, 2) + '\n');
console.log(JSON.stringify(out, null, 2));
