//! # WebAuthn (passkey) verifier
//!
//! Lets the shop owner's passkey (Face ID, fingerprint, phone screen lock) be a
//! signer on the shop account: `Signer::External(this_contract, public_key)`.
//! The key is the passkey's 65-byte uncompressed secp256r1 public key, optionally
//! followed by its credential ID. Like the Ed25519 verifier, the passkey needs no
//! Stellar account and holds no XLM; a relayer pays the fees.
//!
//! A thin contract around OpenZeppelin's `stellar_accounts::verifiers::webauthn`
//! module, which checks the challenge, the user-present and user-verified flags
//! and the secp256r1 signature. It keeps no state.
#![no_std]

use soroban_sdk::{contract, contractimpl, panic_with_error, xdr::FromXdr, Bytes, BytesN, Env, Vec};
use stellar_accounts::verifiers::{
    webauthn::{self, WebAuthnError, WebAuthnSigData},
    Verifier,
};

#[contract]
pub struct WebAuthnVerifier;

#[contractimpl]
impl Verifier for WebAuthnVerifier {
    type KeyData = Bytes;
    // The shop account hands every signature over as bytes, so the passkey's
    // assertion arrives as the XDR of a `WebAuthnSigData` and is decoded here.
    type SigData = Bytes;

    fn verify(e: &Env, hash: Bytes, key_data: Bytes, sig_data: Bytes) -> bool {
        let sig_data = WebAuthnSigData::from_xdr(e, &sig_data)
            .unwrap_or_else(|_| panic_with_error!(e, WebAuthnError::SignaturePayloadInvalid));
        if key_data.len() < 65 {
            panic_with_error!(e, WebAuthnError::KeyDataInvalid)
        }
        let mut raw = [0u8; 65];
        key_data.slice(0..65).copy_into_slice(&mut raw);
        webauthn::verify(e, &hash, &BytesN::from_array(e, &raw), &sig_data)
    }

    fn canonicalize_key(e: &Env, key_data: Bytes) -> Bytes {
        webauthn::canonicalize_key(e, &key_data)
    }

    fn batch_canonicalize_key(e: &Env, key_data: Vec<Bytes>) -> Vec<Bytes> {
        webauthn::batch_canonicalize_key(e, &key_data)
    }
}

#[cfg(test)]
mod test;
