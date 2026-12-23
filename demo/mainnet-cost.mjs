// What it costs, in XLM, to put Mai Shago Pay's contracts on Stellar mainnet.
// Read-only: simulates each wasm upload against a public mainnet RPC and adds
// up the fees the network asks for. Sends nothing.
import fs from 'node:fs';
import path from 'node:path';
import * as S from '@stellar/stellar-sdk';
const { rpc, Keypair, TransactionBuilder, Networks, Operation, Account } = S;
const RPCS = (process.env.MAINNET_RPC || 'https://mainnet.sorobanrpc.com,https://soroban-rpc.mainnet.stellar.gateway.fm').split(',');
let server;
for (const url of RPCS) { try { const s = new rpc.Server(url); await s.getLatestLedger(); server = s; console.log('rpc', url); break; } catch {} }
if (!server) throw new Error('no mainnet RPC answered');
const dir = process.argv[2] || 'target/wasm32v1-none/release';
const src = new Account(Keypair.random().publicKey(), '0');
let total = 0n;
const rows = [];
for (const f of fs.readdirSync(dir).filter((f) => f.endsWith('.wasm')).sort()) {
  const wasm = fs.readFileSync(path.join(dir, f));
  const t = new TransactionBuilder(src, { fee: '100', networkPassphrase: Networks.PUBLIC })
    .addOperation(Operation.uploadContractWasm({ wasm })).setTimeout(60).build();
  const sim = await server.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) { console.log(f, 'error', sim.error.slice(0, 200)); continue; }
  const fee = BigInt(sim.minResourceFee);
  total += fee;
  rows.push({ wasm: f, bytes: wasm.length, xlm: Number(fee) / 1e7 });
  console.log(f, wasm.length, 'bytes', Number(fee) / 1e7, 'XLM');
}
console.log('total upload fees', Number(total) / 1e7, 'XLM for', rows.length, 'contracts');
if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, ['## Mainnet upload cost (simulated)', '', '| Contract | Bytes | XLM |', '| --- | --- | --- |', ...rows.map((r) => `| ${r.wasm} | ${r.bytes} | ${r.xlm} |`), `| total | | ${Number(total) / 1e7} |`, ''].join('\n'));
