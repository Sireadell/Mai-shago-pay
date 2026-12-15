# Mai Shago Pay

**An AI can pay your suppliers, but only for goods that actually arrived.**

AI agents are starting to pay bills, and a fake or tampered invoice can trick one into paying the wrong person. The usual guard, a spending cap, still lets an agent pay for stock that never came. Mai Shago Pay puts the accounts-payable three-way match inside the shop's own Stellar smart account. The owner raises a purchase order, the supplier invoices against it on-chain, and when the stock arrives the shop confirms how much was actually received. Mai Shago, an AI shopkeeper, can then pay that supplier in USDC, but only the lowest of what was ordered, invoiced and received, oldest invoice first. Any other payment fails on-chain, even if the agent is tricked. No server is trusted.

Why small shops: in Nigeria 31.6% of firms pay for stock with supplier or customer credit and only 5.2% use banks ([World Bank Enterprise Survey 2025](https://www.enterprisesurveys.org/content/dam/enterprisesurveys/documents/country/Nigeria-2025.pdf)), so most supplier payments run on trust.

Entry for **Stellar Hacks: Full Orbit** (Dec 2026). Work in progress: this README only claims what is in the repo today.

## What's here now

- `contracts/invoice-credit`: the centre of the entry. A policy for OpenZeppelin Stellar smart accounts that runs a three-way match. The owner raises a purchase order for a supplier (`raise_order`, needs the smart account's own authorization); the supplier records invoices against it (amount, due date, note), and the total invoiced can never pass the order. The owner confirms an invoice through the smart account, or a receipt confirmer chosen at install (Price Keeper, when stock arrives) confirms it with a receipt hash; either way they state the value actually received, and the invoice becomes payable only up to the lower of that and the invoice. On the agent's `CallContract(USDC)` rule, the policy lets the agent `transfer` to a supplier only up to what is payable and unpaid on that supplier's confirmed invoices. A short delivery is paid short. Rejecting or writing off a pending invoice frees its share of the order. `verified_unpaid` lists a supplier's confirmed, unpaid invoices for anyone (a lender, say) to read. Plain payments settle the oldest due invoice first; a muxed recipient whose id is an invoice number pays that invoice only. Overpaying, paying twice, paying an unconfirmed invoice and paying a supplier with nothing owed all fail. Each supplier gets an on-time / late record anyone can read, and only the supplier can write off a debt. 31 unit tests plus a property test (60 random runs of 80 steps, with short and over-counted deliveries) that checks the books against a simple model. CI runs them on every push.
- `contracts/shop-account`: the shop owner's OpenZeppelin smart account. It starts with one owner rule; the owner adds a `CallContract(USDC)` rule for Mai Shago's agent key with both policies attached. Three end-to-end tests use a real Stellar asset contract and real auth entries for the agent's payment: the agent pays exactly what arrived, can't pay more, can't pay twice, can't pay a stranger and can't pay before the stock is confirmed.
- `contracts/supplier-allowlist`: a policy contract for OpenZeppelin Stellar smart accounts (`stellar-accounts` 0.8.0). Attached to the agent's `CallContract(USDC)` rule, it only lets the agent `transfer` to suppliers the owner approved. Adding or removing a supplier needs the smart account's own authorization, so the agent can't approve a supplier for itself. It also refuses transfers that are not from the smart account and zero amounts. Each approval emits a `TransferApproved` event; the payment book itself reads the USDC contract's own `transfer` events. Muxed recipients match by base address on purpose, so each invoice can get its own payment address. 17 unit tests.

## On Stellar testnet

Both policy contracts are live on testnet, deployed by the `Deploy to Stellar testnet` GitHub Action (IDs also in `deployments/testnet.json`):

- `invoice-credit`: [CBVSGRPP6WQIPTOVYAFDEKNT4T4OPIPVJ2BU5ECYMQXUKKS4SZNXSFNB](https://stellar.expert/explorer/testnet/contract/CBVSGRPP6WQIPTOVYAFDEKNT4T4OPIPVJ2BU5ECYMQXUKKS4SZNXSFNB)
- `supplier-allowlist`: [CAV2QEOTLGJ25RGYU4UEVSCC2CRTLKSUZR2KTFVXWA5JI5LYDRVGNCEB](https://stellar.expert/explorer/testnet/contract/CAV2QEOTLGJ25RGYU4UEVSCC2CRTLKSUZR2KTFVXWA5JI5LYDRVGNCEB)

They aren't attached to a smart account yet; that's the next step.

## Not done yet

A smart account on testnet using these policies, the owner's passkey account, the spending limit, the Price Keeper receipt step, fee sponsoring, the agent tool and the demo. Mai Shago itself is earlier work and lives in its own repo.

## How to run

```sh
cargo test
stellar contract build
```

Needs Rust with the `wasm32v1-none` target and Stellar CLI 30.

## Warning

Testnet only. Smart Account Kit and these policies are unaudited. Like every `stellar-accounts` policy, the invoice policy trusts the smart account that calls it; the payment book reads the USDC contract's own `transfer` events as proof that money moved.
