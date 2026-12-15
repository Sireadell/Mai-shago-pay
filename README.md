# Mai Shago Pay

**An AI can pay your suppliers, but only for goods that actually arrived.**

AI agents are starting to pay bills, and a fake or tampered invoice can trick one into paying the wrong person. The usual guard, a spending cap, still lets an agent pay for stock that never came. Mai Shago Pay puts the accounts-payable three-way match inside the shop's own Stellar smart account. The owner raises a purchase order, the supplier invoices against it on-chain, and when the stock arrives the shop confirms how much was actually received. Mai Shago, an AI shopkeeper, can then pay that supplier in USDC, but only the lowest of what was ordered, invoiced and received, oldest invoice first. Any other payment fails on-chain, even if the agent is tricked. No server is trusted.

Why small shops: in Nigeria 31.6% of firms pay for stock with supplier or customer credit and only 5.2% use banks ([World Bank Enterprise Survey 2025](https://www.enterprisesurveys.org/content/dam/enterprisesurveys/documents/country/Nigeria-2025.pdf)), so most supplier payments run on trust.

Entry for **Stellar Hacks: Full Orbit** (Dec 2026). Work in progress: this README only claims what is in the repo today.

## How it works

1. **Order.** The owner raises a purchase order for a supplier from the shop's smart account.
2. **Invoice.** The supplier records an invoice against that order on-chain. It can never bill more than was ordered.
3. **Receipt.** When the stock arrives, the owner (or Price Keeper, the shop's stock app) confirms how much actually came. One delivery receipt confirms one invoice.
4. **Pay.** Mai Shago's agent key can now pay that supplier in USDC, up to the lowest of ordered, invoiced and received. Every other payment fails inside the smart account, whatever the agent was told.

## Stellar features used

- **OpenZeppelin smart accounts** (`stellar-accounts` 0.8.0): context rules give the agent its own key, limited to `transfer` on the USDC contract.
- **Custom account policies**: `invoice-credit` and `supplier-allowlist` run inside the account's `__check_auth`, so the rules hold on-chain, not on a server.
- **Stellar Asset Contract for USDC**: payments are ordinary token transfers; the payment book reads the token's own `transfer` events.
- **Muxed addresses**: each invoice can get its own payment address (supplier plus invoice number), so a payment can target one invoice only.
- **Soroban events**: orders, invoices, confirmations and payments are all public events a lender or auditor can follow.

## What's here now

- `contracts/invoice-credit`: the centre of the entry. A policy for OpenZeppelin Stellar smart accounts that runs a three-way match. The owner raises a purchase order for a supplier (`raise_order`, needs the smart account's own authorization); the supplier records invoices against it (amount, due date, note), and the total invoiced can never pass the order. The owner confirms an invoice through the smart account, or a receipt confirmer chosen at install (Price Keeper, when stock arrives) confirms it with a receipt hash; either way they state the value actually received, and the invoice becomes payable only up to the lower of that and the invoice. On the agent's `CallContract(USDC)` rule, the policy lets the agent `transfer` to a supplier only up to what is payable and unpaid on that supplier's confirmed invoices. A short delivery is paid short. Rejecting or writing off a pending invoice frees its share of the order. `verified_unpaid` lists a supplier's confirmed, unpaid invoices for anyone (a lender, say) to read. Plain payments settle the oldest due invoice first; a muxed recipient whose id is an invoice number pays that invoice only. Overpaying, paying twice, paying an unconfirmed invoice and paying a supplier with nothing owed all fail. Each supplier gets an on-time / late record anyone can read, and only the supplier can write off a debt. One delivery receipt can confirm only one invoice, so a replayed receipt can't unlock a second payment (`receipt_invoice` shows which invoice a receipt confirmed). 36 unit tests plus a property test (60 random runs of 80 steps, with short and over-counted deliveries) that checks the books against a simple model. CI runs them on every push.
- `contracts/shop-account`: the shop owner's OpenZeppelin smart account. It starts with one owner rule; the owner adds a `CallContract(USDC)` rule for Mai Shago's agent key with both policies attached. Three end-to-end tests use a real Stellar asset contract and real auth entries for the agent's payment: the agent pays exactly what arrived, can't pay more, can't pay twice, can't pay a stranger and can't pay before the stock is confirmed.
- `contracts/supplier-allowlist`: a policy contract for OpenZeppelin Stellar smart accounts (`stellar-accounts` 0.8.0). Attached to the agent's `CallContract(USDC)` rule, it only lets the agent `transfer` to suppliers the owner approved. Adding or removing a supplier needs the smart account's own authorization, so the agent can't approve a supplier for itself. It also refuses transfers that are not from the smart account and zero amounts. Each approval emits a `TransferApproved` event; the payment book itself reads the USDC contract's own `transfer` events. Muxed recipients match by base address on purpose, so each invoice can get its own payment address. 17 unit tests.

## On Stellar testnet

Both policy contracts are live on testnet, deployed by the `Deploy to Stellar testnet` GitHub Action (IDs also in `deployments/testnet.json`):

- `invoice-credit`: [CBVSGRPP6WQIPTOVYAFDEKNT4T4OPIPVJ2BU5ECYMQXUKKS4SZNXSFNB](https://stellar.expert/explorer/testnet/contract/CBVSGRPP6WQIPTOVYAFDEKNT4T4OPIPVJ2BU5ECYMQXUKKS4SZNXSFNB)
- `supplier-allowlist`: [CAV2QEOTLGJ25RGYU4UEVSCC2CRTLKSUZR2KTFVXWA5JI5LYDRVGNCEB](https://stellar.expert/explorer/testnet/contract/CAV2QEOTLGJ25RGYU4UEVSCC2CRTLKSUZR2KTFVXWA5JI5LYDRVGNCEB)

They are attached to a real shop smart account in the `Testnet demo` GitHub Action (`demo/run.mjs`). It deploys a shop account, gives the AI agent a key that can only pay through both policies, and tries four payments. Every signature is real; nothing is mocked. Latest run (2026-12-15), shop account [CCYLHF7R…](https://stellar.expert/explorer/testnet/contract/CCYLHF7RDWL2Z4C7JHU75R5TJUICHBAEPMOBMY2X4CJKN6RX4MKROH3I):

| Step | Result | Proof |
| --- | --- | --- |
| Owner lets the agent pay, only through both policies | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/b253bace76fbbb2555e0764e567c0d35a84ec0227b4a811e83e366e7e32b44d4) |
| Owner orders 100 USDC of rice | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/4eec4f045d00fda0c6f25166340698dd5fff26c9d4b9e538cbd042e61b8d10ee) |
| Supplier bills 100 USDC against that order | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/e2950c51764c48bd1f03137c95ca2bc2273632be46c115ec01173ce7ffe97a4d) |
| Owner confirms only 7 bags (70 USDC) arrived | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/19060d2a59183c2e898622c1324d70fe8df6955f080f9c51791e51e9e44034de) |
| Agent tries to pay the full 71 USDC | refused | more than the shop owes for goods that arrived (error 3309) |
| Agent pays the 70 USDC that arrived | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/852a47750dd7ddb461821b9e0396427f7f51a5550eac5b9e2275ae81ca6e7d32) |
| A tricked agent tries to pay a stranger 10 USDC | refused | supplier is not on the approved list (error 3205) |
| Owner orders 50 USDC of sugar | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/b5db6006f37e5bc82b57b3d7f6e2e66f6f5cff8808d81c5eb79845800d705c6b) |
| Supplier bills 50 USDC before the sugar arrives | allowed | [transaction](https://stellar.expert/explorer/testnet/tx/258599cb1d332c35f31e7447c12e6039be2d662e14133c8d7fbca121efac3c7f) |
| Agent tries to pay for sugar nobody has counted | refused | more than the shop owes for goods that arrived (error 3309) |

Balances after: shop 930 USDC, supplier 70 USDC, stranger 0 USDC. A blocked payment is stopped when the network simulates it, which runs the same checks as the ledger, so it is never sent; the reason shown is the policy's own error code. Full record in `deployments/testnet-demo.json`.

## Earlier work (not part of this entry)

Everything in this repo was written during the hackathon, from 14 Dec 2026. Mai Shago, the AI shopkeeper that will propose payments, is earlier work in its own repo, [Sireadell/mai-shago](https://github.com/Sireadell/mai-shago) (created 11 Dec 2026). It holds the agent itself, reading supplier price lists sent on WhatsApp, the shop's credit book and the voice replies. None of that code is copied here, and the demo above doesn't need it.

## Not done yet

The owner's passkey account, the spending limit, the Price Keeper receipt step, fee sponsoring, the agent tool, the tricked-agent demo, naira cash-out through a test anchor, the threat model page and the demo video.

## How to run

```sh
cargo test
stellar contract build
```

Needs Rust with the `wasm32v1-none` target and Stellar CLI 30.

## Warning

Testnet only. Smart Account Kit and these policies are unaudited. Like every `stellar-accounts` policy, the invoice policy trusts the smart account that calls it; the payment book reads the USDC contract's own `transfer` events as proof that money moved.
