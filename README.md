# Mai Shago Pay

**An AI can pay your suppliers, but only for goods that actually arrived.**

AI agents are starting to pay bills, and a fake or tampered invoice can trick one into paying the wrong person. The usual guard, a spending cap, still lets an agent pay for stock that never came. Mai Shago Pay puts the accounts-payable delivery check (pay only what was invoiced and received) inside the shop's own Stellar smart account. The owner-signed purchase order, which makes it a full three-way match, is being added next. A supplier records a delivery on credit as an on-chain invoice; when the stock is received, the shop confirms it. Mai Shago, an AI shopkeeper, can then pay that supplier in USDC, but only up to what is owed on confirmed invoices, oldest first. Any other payment fails on-chain, even if the agent is tricked. No server is trusted.

Why small shops: in Nigeria 31.6% of firms pay for stock with supplier or customer credit and only 5.2% use banks ([World Bank Enterprise Survey 2025](https://www.enterprisesurveys.org/content/dam/enterprisesurveys/documents/country/Nigeria-2025.pdf)), so most supplier payments run on trust.

Entry for **Stellar Hacks: Full Orbit** (Dec 2026). Work in progress: this README only claims what is in the repo today.

## What's here now

- `contracts/invoice-credit`: the centre of the entry. A policy for OpenZeppelin Stellar smart accounts. A supplier records an invoice (amount, due date, note); the owner confirms it through the smart account, or a receipt confirmer chosen at install (Price Keeper, when stock arrives) confirms it with a receipt hash. On the agent's `CallContract(USDC)` rule, the policy lets the agent `transfer` to a supplier only up to what is owed on that supplier's confirmed invoices. Plain payments settle the oldest due invoice first; a muxed recipient whose id is an invoice number pays that invoice only. Overpaying, paying twice, paying an unconfirmed invoice and paying a supplier with nothing owed all fail. Each supplier gets an on-time / late record anyone can read, and only the supplier can write off a debt. 22 unit tests plus a property test (60 random runs of 80 steps) that checks the books against a simple model.
- `contracts/supplier-allowlist`: a policy contract for OpenZeppelin Stellar smart accounts (`stellar-accounts` 0.8.0). Attached to the agent's `CallContract(USDC)` rule, it only lets the agent `transfer` to suppliers the owner approved. Adding or removing a supplier needs the smart account's own authorization, so the agent can't approve a supplier for itself. It also refuses transfers that are not from the smart account and zero amounts. Each approval emits a `TransferApproved` event; the payment book itself reads the USDC contract's own `transfer` events. Muxed recipients match by base address on purpose, so each invoice can get its own payment address. 17 unit tests.

## Not done yet

Testnet deploy, the owner's passkey account, the spending limit, the Price Keeper receipt step, fee sponsoring, the agent tool and the demo. Mai Shago itself is earlier work and lives in its own repo.

## How to run

```sh
cargo test
stellar contract build
```

Needs Rust with the `wasm32v1-none` target and Stellar CLI 30.

## Warning

Testnet only. Smart Account Kit and these policies are unaudited. Like every `stellar-accounts` policy, the invoice policy trusts the smart account that calls it; the payment book reads the USDC contract's own `transfer` events as proof that money moved.
