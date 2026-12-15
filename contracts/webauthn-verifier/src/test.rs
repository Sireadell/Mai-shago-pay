extern crate std;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use p256::ecdsa::{signature::hazmat::PrehashSigner, Signature, SigningKey};
use p256::SecretKey;
use soroban_sdk::{xdr::ToXdr, Bytes, BytesN, Env};
use stellar_accounts::verifiers::webauthn::WebAuthnSigData;

use crate::{WebAuthnVerifier, WebAuthnVerifierClient};

fn key() -> SigningKey {
    SigningKey::from(&SecretKey::from_slice(&[9u8; 32]).unwrap())
}

fn pubkey(e: &Env, k: &SigningKey) -> Bytes {
    Bytes::from_slice(e, k.verifying_key().to_encoded_point(false).as_bytes())
}

fn sha(e: &Env, b: &Bytes) -> [u8; 32] {
    e.crypto().sha256(b).to_array()
}

/// What a browser's navigator.credentials.get() returns, signed over `payload`.
fn assertion(e: &Env, k: &SigningKey, payload: &[u8; 32], flags: u8, kind: &str) -> Bytes {
    let mut ad = [0u8; 37];
    ad[32] = flags;
    let auth = Bytes::from_array(e, &ad);
    let cd = std::format!(
        r#"{{"type":"{kind}","challenge":"{}","origin":"https://sireadell.github.io","crossOrigin":false}}"#,
        URL_SAFE_NO_PAD.encode(payload)
    );
    let client = Bytes::from_slice(e, cd.as_bytes());
    let mut msg = auth.clone();
    msg.extend_from_array(&sha(e, &client));
    let sig: Signature = k.sign_prehash(&sha(e, &msg)).unwrap();
    let sig = sig.normalize_s().unwrap_or(sig).to_bytes();
    let mut raw = [0u8; 64];
    raw.copy_from_slice(&sig);
    WebAuthnSigData { signature: BytesN::from_array(e, &raw), authenticator_data: auth, client_data: client }.to_xdr(e)
}

fn setup<'a>() -> (Env, WebAuthnVerifierClient<'a>) {
    let e = Env::default();
    let c = WebAuthnVerifierClient::new(&e, &e.register(WebAuthnVerifier, ()));
    (e, c)
}

#[test]
fn accepts_a_passkey_signature() {
    let (e, c) = setup();
    let k = key();
    let payload = [3u8; 32];
    let sig = assertion(&e, &k, &payload, 0x05, "webauthn.get");
    assert!(c.verify(&Bytes::from_array(&e, &payload), &pubkey(&e, &k), &sig));
}

#[test]
fn refuses_another_payload_key_or_a_missing_fingerprint() {
    let (e, c) = setup();
    let k = key();
    let payload = [3u8; 32];
    let good = assertion(&e, &k, &payload, 0x05, "webauthn.get");
    // Signed for a different transaction.
    assert!(c.try_verify(&Bytes::from_array(&e, &[4u8; 32]), &pubkey(&e, &k), &good).is_err());
    // Someone else's passkey.
    let other = SigningKey::from(&SecretKey::from_slice(&[10u8; 32]).unwrap());
    assert!(c.try_verify(&Bytes::from_array(&e, &payload), &pubkey(&e, &other), &good).is_err());
    // Phone unlocked but the user was not verified (no Face ID / fingerprint).
    let no_uv = assertion(&e, &k, &payload, 0x01, "webauthn.get");
    assert!(c.try_verify(&Bytes::from_array(&e, &payload), &pubkey(&e, &k), &no_uv).is_err());
    // A registration ceremony, not a sign-in.
    let create = assertion(&e, &k, &payload, 0x05, "webauthn.create");
    assert!(c.try_verify(&Bytes::from_array(&e, &payload), &pubkey(&e, &k), &create).is_err());
}

#[test]
fn credential_id_suffix_is_not_part_of_the_key() {
    let (e, c) = setup();
    let k = key();
    let mut with_id = pubkey(&e, &k);
    with_id.extend_from_array(&[0xAA; 16]);
    assert_eq!(c.canonicalize_key(&with_id), pubkey(&e, &k));
    // Garbage instead of a passkey assertion.
    assert!(c.try_verify(&Bytes::from_array(&e, &[5u8; 32]), &with_id, &Bytes::from_array(&e, &[1u8; 10])).is_err());
    let payload = [5u8; 32];
    let sig = assertion(&e, &k, &payload, 0x05, "webauthn.get");
    assert!(c.verify(&Bytes::from_array(&e, &payload), &with_id, &sig));
}
