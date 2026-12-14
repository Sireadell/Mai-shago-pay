# Mai Shago Pay

Supplier credit for small shops on Stellar. The shop owner sets the rules once with a passkey; Mai Shago, an AI shopkeeper, restocks and pays suppliers only inside those rules; every rule is enforced on-chain by the shop's smart account, not by a server.

Entry for **Stellar Hacks: Full Orbit** (Dec 2026). Work in progress: this README only claims what is in the repo today.

## What's here now

- `contracts/supplier-allowlist`: a policy contract for OpenZeppelin Stellar smart accounts (`stellar-accounts` 0.8.0). Attached to the agent's `CallContract(USDC)` rule, it only lets the agent `transfer` to suppliers the owner approved. Adding or removing a supplier needs the smart account's own authorization, so the agent can't approve a supplier for itself. It also refuses transfers that are not from the smart account and zero amounts. Each approval emits a `TransferApproved` event; the payment book itself reads the USDC contract's own `transfer` events. Muxed recipients match by base address on purpose, so each invoice can get its own payment address. 17 unit tests.

## Not done yet

Testnet deploy, the owner's passkey account, the spending limit, the supplier tab over MPP sessions, fee sponsoring, the agent tool and the demo. Mai Shago itself is earlier work and lives in its own repo.

## How to run

```sh
cargo test
stellar contract build
```

Needs Rust with the `wasm32v1-none` target and Stellar CLI 30.

## Warning

Testnet only. Smart Account Kit and this policy are unaudited.
