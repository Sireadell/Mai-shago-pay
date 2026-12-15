//! # Spending cap policy
//!
//! The base layer under the invoice check: the shop's agent can move at most
//! `spending_limit` of the token in any rolling `period_ledgers` window, even
//! for confirmed invoices to approved suppliers. Attach it to the same
//! `CallContract(USDC)` rule as `supplier-allowlist` and `invoice-credit`.
//!
//! This is a thin contract around OpenZeppelin's
//! `stellar_accounts::policies::spending_limit` module, so the rolling-window
//! maths is theirs, not ours. Only the smart account (the owner's rule) can
//! change the cap, so the agent can't raise its own limit.
//!
//! Errors come from that module (3220 to 3227); 3221 means the cap would be
//! passed.
#![no_std]

use soroban_sdk::{auth::Context, contract, contractimpl, Address, Env, Vec};
use stellar_accounts::{
    policies::{
        spending_limit::{self, SpendingLimitAccountParams, SpendingLimitData},
        Policy,
    },
    smart_account::{ContextRule, Signer},
};

#[contract]
pub struct SpendingCap;

#[contractimpl]
impl Policy for SpendingCap {
    type AccountParams = SpendingLimitAccountParams;

    fn enforce(
        e: &Env,
        context: Context,
        authenticated_signers: Vec<Signer>,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        spending_limit::enforce(e, &context, &authenticated_signers, &context_rule, &smart_account)
    }

    fn install(
        e: &Env,
        install_params: SpendingLimitAccountParams,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        spending_limit::install(e, &install_params, &context_rule, &smart_account)
    }

    fn uninstall(e: &Env, context_rule: ContextRule, smart_account: Address) {
        spending_limit::uninstall(e, &context_rule, &smart_account)
    }
}

#[contractimpl]
impl SpendingCap {
    /// Changes the cap. Needs the smart account's own authorization, which
    /// the agent's rule can't give (it only covers the token contract).
    pub fn set_spending_limit(
        e: &Env,
        spending_limit: i128,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        spending_limit::set_spending_limit(e, spending_limit, &context_rule, &smart_account)
    }

    /// The cap, its period and what has been spent in the current window.
    pub fn get_spending_limit(e: &Env, context_rule_id: u32, smart_account: Address) -> SpendingLimitData {
        spending_limit::get_spending_limit_data(e, context_rule_id, &smart_account)
    }
}

#[cfg(test)]
mod test;
