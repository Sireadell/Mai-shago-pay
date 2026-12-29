# Mai Shago Pay: threat model

What can go wrong when an agent pays a shop's suppliers, and what stops it. Each line points to the code that does the stopping and the test or testnet proof that shows it working. Everything here runs on Stellar testnet; the contracts are not audited.

## What we protect

- **The shop's money:** USDC held by the shop's smart account.
- **The shop's rules:** who may pay, whom, how much, and for which bills.
- **The supplier's record:** what was billed, counted in and paid, which a lender may rely on.

## Who might attack

- **A tricked or broken agent:** a bill message or a web page talks it into paying the wrong thing.
- **Someone who steals the agent's key.**
- **A dishonest supplier:** bills more than it sent, or bills twice.
- **Someone who steals the stock app's key.**
- **A stranger** who wants the shop to pay them.

## Attacks and what stops them

| Attack | What stops it | Shown by |
| --- | --- | --- |
| Agent is talked into paying a stranger | Supplier allowlist policy: only approved suppliers can be paid (error 3205) | `supplier-allowlist` tests; PROOF section 13 |
| Agent pays a bill before the stock arrives | Invoice policy: only bills confirmed by the owner or a stock receipt can be paid (error 3309) | `refuses_unconfirmed_invoice`; PROOF section 1 |
| A fake message rushes the agent into paying a real bill early | Invoice policy: a bill can't be paid before its due date, unless the owner allowed paying early (error 3328) | `a_bill_is_not_paid_before_it_is_due`; PROOF section 14 |
| Supplier bills more than it delivered | A bill's payable amount is the lowest of the bill, the stock counted in and the order | `short_delivery_pays_only_what_arrived`; PROOF section 1 |
| Supplier bills more than was ordered | Bills must point to an open order, and the order caps what can be billed | `order_caps_what_the_supplier_can_invoice` |
| Supplier gets paid twice for one delivery | Paid amounts are tracked per bill; one stock receipt can confirm only one bill (error 3323) | `refuses_paying_twice`, `one_receipt_confirms_one_invoice` |
| Agent drains the shop in many small payments | Spending cap policy: at most a set amount per day (error 3221) | `spending-cap` tests; PROOF section 1 |
| Agent's key is stolen | The key can do only what the agent can: the three policies above still apply. The owner removes the agent's rule with a passkey | PROOF sections 3 and 4 |
| Agent tries to give itself more power | Only the owner's passkey can add or change rules; any other signer is refused | PROOF section 4 |
| Someone uses the owner's phone without a face or fingerprint check | The passkey verifier requires user verification (error 3117) | `webauthn-verifier` tests; PROOF section 4 |
| A fake bill message to Mai Shago | The bill reader flags totals that don't add up; the chain still pays only what was counted in | Agent tests; PROOF section 2 |
| Agent tries to pay with the wrong token or call | Policies accept only a USDC `transfer` from the shop account | `refuses_wrong_payer_token_function_rule_and_amount` |
| Books drift after many actions | 4,000 random runs of 200 steps each match a plain model after every step | `Long randomized run` workflow |

## What is not covered yet

- **An owner who allows early payment** (the demo shops allow 30 days, to pay on delivery) can have a real bill paid sooner by a fake message. The money still goes only to that supplier, for stock that arrived. Due dates are set by the supplier on the bill.
- **A stolen stock app key** can confirm bills up to what the owner ordered from approved suppliers. It cannot pay anyone. The owner can reinstall the policy with a new confirmer.
- **A supplier and the stock app working together** could confirm stock that never arrived. This needs a second count or spot checks, which are not built.
- **A lost phone:** passkey recovery is left to the phone's own passkey sync. There is no second owner key yet.
- **The fee payer going down** stops payments but cannot move money.
- **No audit:** the contracts use OpenZeppelin's smart account library but have not been audited.
