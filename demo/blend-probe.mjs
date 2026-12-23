// Reads Blend v2 on Stellar testnet (no writes): the pool's status and the
// USDC and XLM reserves, so the early-pay demo knows the pool is usable.
import * as S from '@stellar/stellar-sdk';
const { rpc, Keypair, TransactionBuilder, Networks, Operation, Address, scValToNative, Account } = S;
const server = new rpc.Server(process.env.RPC_URL || 'https://soroban-testnet.stellar.org');
const src = await fetch('https://raw.githubusercontent.com/blend-capital/blend-utils/main/testnet.contracts.json').then((r) => r.json());
const ids = src.ids ?? src;
console.log('Blend testnet ids:', JSON.stringify(ids));
const POOL = process.env.BLEND_POOL || ids.TestnetV2 || ids.testnetV2;
const USDC = ids.USDC, XLM = ids.XLM;
async function read(contract, fn, ...args) {
  const kp = Keypair.random();
  const t = new TransactionBuilder(new Account(kp.publicKey(), '0'), { fee: '100', networkPassphrase: Networks.TESTNET })
    .addOperation(Operation.invokeContractFunction({ contract, function: fn, args })).setTimeout(60).build();
  const sim = await server.simulateTransaction(t);
  if (rpc.Api.isSimulationError(sim)) return { error: sim.error.slice(0, 300) };
  return scValToNative(sim.result.retval);
}
const big = (_, v) => (typeof v === 'bigint' ? v.toString() : v);
console.log('pool', POOL);
console.log('get_config', JSON.stringify(await read(POOL, 'get_config'), big));
console.log('get_reserve_list', JSON.stringify(await read(POOL, 'get_reserve_list'), big));
for (const [n, a] of [['USDC', USDC], ['XLM', XLM]]) {
  console.log(`get_reserve ${n}`, JSON.stringify(await read(POOL, 'get_reserve', Address.fromString(a).toScVal()), big));
}
