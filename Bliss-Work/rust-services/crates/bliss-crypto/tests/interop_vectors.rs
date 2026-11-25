//! The fixed interoperability vectors shared by the Python and Go test suites
//! (`tests/data/interop_vectors.json`, extracted from both and verified to agree).
//! This is the Rust half of the three-language contract: the same literal bytes,
//! the same expected results.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test code

use bliss_crypto::envelope::{self, FORMAT_V1};
use bliss_crypto::kek::{DevKekProvider, KekProvider};
use bliss_crypto::{CryptoError, Dek};
use serde_json::Value;

fn v() -> Value {
    serde_json::from_str(include_str!("data/interop_vectors.json")).expect("vectors parse")
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str()
        .unwrap_or_else(|| panic!("missing {k}"))
        .to_owned()
}

fn key(v: &Value) -> Dek {
    Dek::from_slice(&hex(&s(v, "key_hex"))).expect("32-byte key")
}

#[test]
fn the_fixed_blob_decrypts_to_the_fixed_plaintext() {
    let v = v();
    let blob = hex(&s(&v, "blob_hex"));
    let parsed = envelope::parse(&blob).unwrap();
    assert_eq!(blob[0], FORMAT_V1);
    assert_eq!(i64::from(parsed.version), v["version"].as_i64().unwrap());
    assert_eq!(parsed.nonce, hex(&s(&v, "nonce_hex")));
    assert_eq!(
        envelope::open(&key(&v), &s(&v, "org_a"), &parsed).unwrap(),
        s(&v, "plaintext")
    );
}

#[test]
fn rust_reproduces_the_fixed_blob_byte_for_byte() {
    let v = v();
    let nonce: [u8; 12] = hex(&s(&v, "nonce_hex")).try_into().unwrap();
    let blob = envelope::seal_with_nonce(
        &key(&v),
        &s(&v, "org_a"),
        v["version"].as_i64().unwrap(),
        nonce,
        &s(&v, "plaintext"),
    )
    .unwrap();
    assert_eq!(blob, hex(&s(&v, "blob_hex")));
}

#[test]
fn the_tampered_variant_and_the_wrong_org_are_rejected() {
    let v = v();
    assert_eq!(
        envelope::open_blob(&key(&v), &s(&v, "org_a"), &hex(&s(&v, "tampered_blob_hex")))
            .unwrap_err(),
        CryptoError::DecryptFailed
    );
    assert_eq!(
        envelope::open_blob(&key(&v), &s(&v, "org_b"), &hex(&s(&v, "blob_hex"))).unwrap_err(),
        CryptoError::DecryptFailed
    );
}

#[test]
fn key_version_boundaries_0_and_65535_round_trip() {
    let v = v();
    for (field, want) in [("blob_v0_hex", 0u16), ("blob_v65535_hex", 65535u16)] {
        let blob = hex(&s(&v, field));
        assert_eq!(envelope::peek_version(&blob).unwrap(), want);
        assert_eq!(
            envelope::open_blob(&key(&v), &s(&v, "org_a"), &blob).unwrap(),
            s(&v, "plaintext")
        );
    }
    // ...and Rust re-creates both boundary blobs exactly.
    let nonce: [u8; 12] = hex(&s(&v, "nonce_hex")).try_into().unwrap();
    for (field, version) in [("blob_v0_hex", 0i64), ("blob_v65535_hex", 65535i64)] {
        assert_eq!(
            envelope::seal_with_nonce(
                &key(&v),
                &s(&v, "org_a"),
                version,
                nonce,
                &s(&v, "plaintext")
            )
            .unwrap(),
            hex(&s(&v, field))
        );
    }
    assert_eq!(
        envelope::seal(&key(&v), &s(&v, "org_a"), 65536, "x").unwrap_err(),
        CryptoError::KeyVersionOutOfRange(65536)
    );
}

#[test]
fn argon2id_derives_the_shared_kek_and_unwraps_the_shared_dek() {
    let v = v();
    let kek =
        DevKekProvider::new(&s(&v, "kek_passphrase"), s(&v, "kek_salt").as_bytes(), 1).unwrap();
    assert_eq!(
        kek.kek_bytes_for_tests().to_vec(),
        hex(&s(&v, "kek_hex")),
        "Argon2id KEK differs from the Python/Go vector"
    );

    let wrapped = hex(&s(&v, "wrapped_dek_hex"));
    let dek = kek.unwrap_sync(&s(&v, "org_a"), &wrapped).unwrap();
    assert_eq!(dek.as_bytes().to_vec(), hex(&s(&v, "dek_hex")));

    // and Rust re-creates the shared wrapped-DEK bytes exactly
    let nonce: [u8; 12] = hex(&s(&v, "wrap_nonce_hex")).try_into().unwrap();
    assert_eq!(
        kek.wrap_with_nonce_for_tests(&s(&v, "org_a"), &dek, nonce)
            .unwrap(),
        wrapped
    );

    // AAD binding on the wrapped DEK, too
    assert!(kek.unwrap_sync(&s(&v, "org_b"), &wrapped).is_err());
}

#[tokio::test]
async fn the_async_provider_path_agrees_with_the_sync_one() {
    let v = v();
    let kek =
        DevKekProvider::new(&s(&v, "kek_passphrase"), s(&v, "kek_salt").as_bytes(), 1).unwrap();
    let dek = kek
        .unwrap(&s(&v, "org_a"), &hex(&s(&v, "wrapped_dek_hex")), 1)
        .await
        .unwrap();
    assert_eq!(dek.as_bytes().to_vec(), hex(&s(&v, "dek_hex")));
}
