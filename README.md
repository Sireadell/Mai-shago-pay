# Mai Shago Pay

**An AI can pay your suppliers, but only for goods that actually arrived.**

AI agents are starting to pay bills, and a fake or tampered invoice can trick one into paying the wrong person. The usual guard, a spending cap, still lets an agent pay for stock that never came. Mai Shago Pay puts the accounts-payable three-way match inside the shop's own Stellar smart account. The owner raises a purchase order, the supplier invoices against it on-chain, and when the stock arrives the shop confirms how much was actually received. Mai Shago, an AI shopkeeper, can then pay that supplier in USDC, but only the lowest of what was ordered, invoiced and received, oldest invoice first. Any other payment fails on-chain, even if the agent is tricked. No server is trusted.

Why small shops: in Nigeria 31.6% of firms pay for stock with supplier or customer credit and only 5.2% use banks ([World Bank Enterprise Survey 2025](https://www.enterprisesurveys.org/content/dam/enterprisesurveys/documents/country/Nigeria-2025.pdf)), so most supplier payments run on trust.

Entry for **Stellar Hacks: Full Orbit** (Dec 2026). Work in progress: this README only claims what is in the repo today.

## How it works

1. **Order.** The owner raises a purchase order for a supplier from the shop's smart account.
2. **Invoice.** The supplier records an invoice against that order on-chain. It can never bill more than was ordered.
3. **Receipt.** When the stock arrives, the owner (or Price Keeper, the shop's stock app) confirms how much actually came. One delivery receipt confirms one invoice.
4. **Pay.** Mai Shago's agent key can now pay that supplier in USDC, up to the lowest of ordered, invoiced and received. Every other payment fails inside the smart account, whatever the agent was told, and a daily cap limits the total even for genuine bills.

## Stellar features used

- **OpenZeppelin smart accounts** (`stellar-accounts` 0.8.0): context rules give the agent its own key, limited to `transfer` on the USDC contract.
- **External Ed25519 signers**: the owner's and the agent's keys are checked by our `ed25519-verifier` contract through OpenZeppelin's `Signer::External`, so neither key needs a Stellar account or any XLM.
- **Fee sponsoring by a relayer**: a separate relayer account sends every transaction and pays the network fee. The shop account holds 0 XLM.
- **Custom account policies**: `invoice-credit`, `supplier-allowlist` and `spending-cap` run inside the account's `__check_auth`, so the rules hold on-chain, not on a server.
- **Stellar Asset Contract for USDC**: payments are ordinary token transfers; the payment book reads the token's own `transfer` events.
- **Muxed addresses**: each invoice can get its own payment address (supplier plus invoice number), so a payment can target one invoice only.
- **Soroban events**: orders, invoices, confirmations and payments are all public events a lender or auditor can follow.

## What's here now

- `contracts/invoice-credit`: the centre of the entry. A policy for OpenZeppelin Stellar smart accounts that runs a three-way match. The owner raises a purchase order for a supplier (`raise_order`, needs the smart account's own authorization); the supplier records invoices against it (amount, due date, note), and the total invoiced can never pass the order. The owner confirms an invoice through the smart account, or a receipt confirmer chosen at install (Price Keeper, when stock arrives) confirms it with a receipt hash; either way they state the value actually received, and the invoice becomes payable only up to the lower of that and the invoice. On the agent's `CallContract(USDC)` rule, the policy lets the agent `transfer` to a supplier only up to what is payable and unpaid on that supplier's confirmed invoices. A short delivery is paid short. Rejecting or writing off a pending invoice frees its share of the order. `verified_unpaid` lists a supplier's confirmed, unpaid invoices for anyone (a lender, say) to read. Plain payments settle the oldest due invoice first; a muxed recipient whose id is an invoice number pays that invoice only. Overpaying, paying twice, paying an unconfirmed invoice and paying a supplier with nothing owed all fail. Each supplier gets an on-time / late record anyone can read, and only the supplier can write off a debt. One delivery receipt can confirm only one invoice, so a replayed receipt can't unlock a second payment (`receipt_invoice` shows which invoice a receipt confirmed). 36 unit tests plus a property test (60 random runs of 80 steps, with short and over-counted deliveries) that checks the books against a simple model. CI runs them on every push.
- `contracts/shop-account`: the shop owner's OpenZeppelin smart account. It starts with one owner rule; the owner adds a `CallContract(USDC)` rule for Mai Shago's agent key with both policies attached. Three end-to-end tests use a real Stellar asset contract and real auth entries for the agent's payment: the agent pays exactly what arrived, can't pay more, can't pay twice, can't pay a stranger and can't pay before the stock is confirmed.
- `contracts/supplier-allowlist`: a policy contract for OpenZeppelin Stellar smart accounts (`stellar-accounts` 0.8.0). Attached to the agent's `CallContract(USDC)` rule, it only lets the agent `transfer` to suppliers the owner approved. Adding or removing a supplier needs the smart account's own authorization, so the agent can't approve a supplier for itself. It also refuses transfers that are not from the smart account and zero amounts. Each approval emits a `TransferApproved` event; the payment book itself reads the USDC contract's own `transfer` events. Muxed recipients match by base address on purpose, so each invoice can get its own payment address. 17 unit tests.
- `contracts/ed25519-verifier`: a verifier contract for OpenZeppelin's `Signer::External`. It checks an Ed25519 signature over the account's auth digest using OpenZeppelin's own `ed25519` verifier module. 3 unit tests.
- `contracts/spending-cap`: the base layer. Attached to the same rule, it lets the agent move at most a set amount of USDC in any rolling period (100 USDC a day in the demo), even for confirmed invoices to approved suppliers. It is a thin contract around OpenZeppelin's own `spending_limit` module, so the rolling-window maths is theirs. Only the smart account can change the cap, so the agent can't raise its own limit. 5 unit tests.

## On Stellar testnet

All four contracts are live on testnet, deployed by the `Deploy to Stellar testnet` GitHub Action (IDs also in `deployments/testnet.json`):

- `invoice-credit`: [CDZDPB5AQSTZDE4NL7UF6UQCMRF7JJJIL3Q2RWCZFCAJ4II2B3L3IRJ2](https://stellar.expert/explorer/testnet/contract/CDZDPB5AQSTZDE4NL7UF6UQCMRF7JJJIL3Q2RWCZFCAJ4II2B3L3IRJ2)
- `supplier-allowlist`: [CDT42PM3G3TYTJJJUIFSA5QIMHYV3Y3NJGBRDJ3V3GH3H4ST2D2MQLQL](https://stellar.expert/explorer/testnet/contract/CDT42PM3G3TYTJJJUIFSA5QIMHYV3Y3NJGBRDJ3V3GH3H4ST2D2MQLQL)
- `spending-cap`: [CARDQ6SWMNZTHUUJA7XA3JX5J6LBP6NS5BCCYBWQSFZXRKET27H2N3FL](https://stellar.expert/explorer/testnet/contract/CARDQ6SWMNZTHUUJA7XA3JX5J6LBP6NS5BCCYBWQSFZXRKET27H2N3FL)
- `ed25519-verifier`: [CATNBY2V2X4NCAL7TIZOIQ436XTXH45ASOUHJZS7BZJPKBUD65GZWJCP](https://stellar.expert/explorer/testnet/contract/CATNBY2V2X4NCAL7TIZOIQ436XTXH45ASOUHJZS7BZJPKBUD65GZWJCP)

They are attached to a real shop smart account in the `Testnet demo` GitHub Action (`demo/run.mjs`). It deploys a shop account, gives the AI agent a key that can only pay through all three policies (at most 100 USDC a day), and tries six payments. Every signature is real; nothing is mocked. Latest run (2026-12-15), shop account [CBTLZOT7…](https://stellar.expert/explorer/testnet/contract/CBTLZOT7JDOENZLEVSCSK4DLK6YRWNMSV6ZGG7XMYEHIRJDBDLEYEUMM):

| Step | Result | Proof |
| --- | --- | --- |
| Owner lets the agent pay, only through all three policies (100 USDC a day at most) | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/d9081bbb11501be26130ee3e25b3c2ecfb365d98b6779b993585bf14f79ac80a) |
| Owner orders 100 USDC of rice | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/2f9a8b8844d094bdc1abbcac9a6ebc6f56f5d4c4b406efb6854b8186972f1681) |
| Supplier bills 100 USDC against that order | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/c3a22cf555b3f85339553b917082d2f28fc239b0bfa43860e1a8054e9febeb94) |
| Owner confirms only 7 bags (70 USDC) arrived | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/e0e10a422757deda6f0f2657c78d489d35051b39d5adac5e0f2d3a2a0b448add) |
| Agent tries to pay the full 71 USDC | refused | more than the shop owes for goods that arrived (error 3309) |
| Agent pays the 70 USDC that arrived | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/20435b10b081f9fad7f0fd05d5319e62a7ecc790efc2f85d3dc22b6d999a73cb) |
| A tricked agent tries to pay a stranger 10 USDC | refused | supplier is not on the approved list (error 3205) |
| Owner orders 50 USDC of sugar | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/661e845c675bed1957fc6861ee51acf2cfe5c3e65fa6c26f29fe5cac26593a24) |
| Supplier bills 50 USDC before the sugar arrives | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/818c44aed6c5b64d29100dd40c4121ef585ff443d10df25db6d4564ab1315081) |
| Agent tries to pay 30 USDC toward sugar nobody has counted | refused | more than the shop owes for goods that arrived (error 3309) |
| Owner confirms all 5 bags of sugar arrived | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/a0ea7f28645e89f1b79b0f02e300665dd2a626db95d898dbc9d1f7fbe31dbe90) |
| Agent tries to pay the 50 USDC sugar bill, which would pass today's limit | refused | over the agent's 100 USDC daily limit (error 3221) |

Balances after: shop 930 USDC, supplier 70 USDC, stranger 0 USDC. A blocked payment is stopped when the network simulates it, which runs the same checks as the ledger, so it is never sent; the reason shown is the error code of the first policy that refused it.

No XLM on the shop's side: the shop account holds 0 XLM, the owner's and agent's keys have no Stellar account at all, and every fee was paid by the relayer [GCGMJBHH…](https://stellar.expert/explorer/testnet/account/GCGMJBHHGQ3RQV4SCBSUSNGD6ZIBY5VZLIVYYWKESIXOYVN2PELTBUJM). Full record in `deployments/testnet-demo.json`.

## Earlier work (not part of this entry)

Everything in this repo was written during the hackathon, from 14 Dec 2026. Mai Shago, the AI shopkeeper that will propose payments, is earlier work in its own repo, [Sireadell/mai-shago](https://github.com/Sireadell/mai-shago) (created 11 Dec 2026). It holds the agent itself, reading supplier price lists sent on WhatsApp, the shop's credit book and the voice replies. None of that code is copied here, and the demo above doesn't need it.

## Not done yet

The owner's passkey account, the Price Keeper receipt step, the agent tool, the tricked-agent demo, naira cash-out through a test anchor, the threat model page and the demo video.

## How to run

```sh
cargo test
stellar contract build
```

Needs Rust with the `wasm32v1-none` target and Stellar CLI 30.

## Warning

Testnet only. Smart Account Kit and these policies are unaudited. Like every `stellar-accounts` policy, the invoice policy trusts the smart account that calls it; the payment book reads the USDC contract's own `transfer` events as proof that money moved.
