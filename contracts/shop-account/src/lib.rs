//! # Shop account
//!
//! The shop owner's OpenZeppelin smart account. It is created with one
//! `Default` rule holding the owner's signer (a Stellar key today, a passkey
//! through an external verifier later). The owner then adds a
//! `CallContract(USDC)` rule for Mai Shago's agent key with the
//! `invoice-credit` and `supplier-allowlist` policies attached, so the agent
//! can only pay what the three-way match allows.
#![no_std]

use soroban_sdk::{
    auth::{Context, CustomAccountInterface},
    contract, contractimpl,
    crypto::Hash,
    vec, Address, BytesN, Env, Map, String, Symbol, Val, Vec,
};
use stellar_accounts::smart_account::{
    add_context_rule, do_check_auth, AuthDigestPreimage, AuthPayload, ContextRule, ContextRuleType, ExecutionEntryPoint, Signer,
    SmartAccount, SmartAccountError,
};

#[contract]
pub struct ShopAccount;

#[contractimpl]
impl ShopAccount {
    /// Creates the account with the owner as the only signer on a `Default`
    /// rule (rule id 0), which can manage every other rule.
    pub fn __constructor(e: &Env, owner: Signer) {
        add_context_rule(
            e,
            &ContextRuleType::Default,
            &String::from_str(e, "owner"),
            None,
            &vec![e, owner],
            &Map::new(e),
        );
    }
}

#[contractimpl]
impl CustomAccountInterface for ShopAccount {
    type Error = SmartAccountError;
    type Signature = AuthPayload;

    fn __check_auth(
        e: Env,
        signature_payload: Hash<32>,
        signatures: AuthPayload,
        auth_contexts: Vec<Context>,
    ) -> Result<(), Self::Error> {
        do_check_auth(&e, &signature_payload, &signatures, &auth_contexts)
    }
}

#[contractimpl(contracttrait)]
impl SmartAccount for ShopAccount {}

#[contractimpl(contracttrait)]
impl ExecutionEntryPoint for ShopAccount {}

#[cfg(test)]
mod test;
