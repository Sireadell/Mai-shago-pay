//! # Ed25519 verifier
//!
//! Lets a smart account accept a plain Ed25519 key as a signer
//! (`Signer::External(this_contract, public_key)`). Unlike a `Delegated`
//! signer, the key needs no Stellar account and so never holds XLM: a relayer
//! pays the fees. The shop owner's command-line key and the agent's key use
//! it; the owner's passkey will use a WebAuthn verifier the same way.
//!
//! A thin contract around OpenZeppelin's `stellar_accounts::verifiers::ed25519`
//! module. It keeps no state.
#![no_std]

use soroban_sdk::{contract, contractimpl, Bytes, BytesN, Env, Vec};
use stellar_accounts::verifiers::{ed25519, Verifier};

#[contract]
pub struct Ed25519Verifier;

#[contractimpl]
impl Verifier for Ed25519Verifier {
    type KeyData = BytesN<32>;
    type SigData = BytesN<64>;

    fn verify(e: &Env, hash: Bytes, key_data: BytesN<32>, sig_data: BytesN<64>) -> bool {
        ed25519::verify(e, &hash, &key_data, &sig_data)
    }

    fn canonicalize_key(e: &Env, key_data: BytesN<32>) -> Bytes {
        ed25519::canonicalize_key(e, &key_data)
    }

    fn batch_canonicalize_key(e: &Env, key_data: Vec<BytesN<32>>) -> Vec<Bytes> {
        ed25519::batch_canonicalize_key(e, &key_data)
    }
}

#[cfg(test)]
mod test;
