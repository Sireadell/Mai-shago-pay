extern crate std;

use ed25519_dalek::{Signer as _, SigningKey};
use soroban_sdk::{Bytes, BytesN, Env};

use crate::{Ed25519Verifier, Ed25519VerifierClient};

fn setup<'a>() -> (Env, Ed25519VerifierClient<'a>, SigningKey) {
    let e = Env::default();
    let c = Ed25519VerifierClient::new(&e, &e.register(Ed25519Verifier, ()));
    let key = SigningKey::from_bytes(&[7u8; 32]);
    (e, c, key)
}

#[test]
fn accepts_a_good_signature() {
    let (e, c, key) = setup();
    let msg = [1u8; 32];
    let sig = key.sign(&msg).to_bytes();
    let pk = BytesN::from_array(&e, &key.verifying_key().to_bytes());
    assert!(c.verify(&Bytes::from_array(&e, &msg), &pk, &BytesN::from_array(&e, &sig)));
}

#[test]
fn refuses_a_wrong_message_key_or_signature() {
    let (e, c, key) = setup();
    let msg = [1u8; 32];
    let sig = BytesN::from_array(&e, &key.sign(&msg).to_bytes());
    let pk = BytesN::from_array(&e, &key.verifying_key().to_bytes());
    // Wrong message.
    assert!(c.try_verify(&Bytes::from_array(&e, &[2u8; 32]), &pk, &sig).is_err());
    // Wrong key.
    let other = SigningKey::from_bytes(&[8u8; 32]);
    let pk2 = BytesN::from_array(&e, &other.verifying_key().to_bytes());
    assert!(c.try_verify(&Bytes::from_array(&e, &msg), &pk2, &sig).is_err());
    // Tampered signature.
    let mut bad = key.sign(&msg).to_bytes();
    bad[0] ^= 1;
    assert!(c.try_verify(&Bytes::from_array(&e, &msg), &pk, &BytesN::from_array(&e, &bad)).is_err());
}

#[test]
fn canonical_key_is_the_raw_key() {
    let (e, c, key) = setup();
    let raw = key.verifying_key().to_bytes();
    let pk = BytesN::from_array(&e, &raw);
    assert_eq!(c.canonicalize_key(&pk), Bytes::from_array(&e, &raw));
}
