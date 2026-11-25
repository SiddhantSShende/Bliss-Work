//! Python -> Rust: everything the REAL, deployed Python `Cryptor` wrote (see
//! `tests/interop/gen_python_corpus.py`) must be readable here, through the full Rust
//! `Cryptor` path: Python-wrapped DEKs in `org_keys`-shaped rows, Python ciphertexts
//! across two rotations, and Python blind indexes for a Unicode-heavy input list.
//!
//! `tests/data/python_generated.json` is committed; regenerate it with
//! `tests/interop/run-interop.sh`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test code

use std::time::Duration;

use bliss_crypto::kek::DevKekProvider;
use bliss_crypto::store::memory::MemoryDekStore;
use bliss_crypto::{BlindIndexKey, CryptoError, Cryptor, DekStore};
use serde_json::Value;

fn corpus() -> Value {
    serde_json::from_str(include_str!("data/python_generated.json")).expect("corpus parses")
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn text(v: &Value) -> &str {
    v.as_str().expect("string")
}

/// Build the Rust `Cryptor` exactly as `build_cryptor` builds the Python one.
fn cryptor_for(kek: &Value) -> Cryptor<DevKekProvider, MemoryDekStore> {
    let provider = DevKekProvider::new(
        text(&kek["passphrase"]),
        text(&kek["salt"]).as_bytes(),
        kek["version"].as_i64().unwrap(),
    )
    .expect("kek");
    Cryptor::new(
        provider,
        MemoryDekStore::new(),
        BlindIndexKey::from_secret(text(&kek["blind_index_secret"])),
        Duration::from_secs(300),
    )
}

async fn seed(c: &Cryptor<DevKekProvider, MemoryDekStore>, org: &Value) {
    let mut tx = c.store().begin();
    for r in org["rows"].as_array().unwrap() {
        let (v, wrapped) = (r["version"].as_i64().unwrap(), hex(text(&r["wrapped_hex"])));
        c.store()
            .insert_new(&mut tx, text(&org["org"]), v, &wrapped)
            .await
            .unwrap();
        if r["retired"].as_bool().unwrap() {
            c.store()
                .retire(&mut tx, text(&org["org"]), v)
                .await
                .unwrap();
        }
    }
    tx.commit();
}

#[tokio::test]
async fn every_python_ciphertext_decrypts_through_the_rust_cryptor() {
    let corpus = corpus();
    let (mut total, mut versions_seen) = (0usize, std::collections::BTreeSet::new());
    for entry in corpus["keks"].as_array().unwrap() {
        let c = cryptor_for(&entry["kek"]);
        for org in entry["orgs"].as_array().unwrap() {
            seed(&c, org).await;
            let org_id = text(&org["org"]);
            for b in org["blobs"].as_array().unwrap() {
                let blob = hex(text(&b["blob_hex"]));
                let mut tx = c.store().begin();
                let got = c
                    .decrypt(&mut tx, org_id, Some(&blob))
                    .await
                    .unwrap_or_else(|e| panic!("org {org_id}: {e}"));
                assert_eq!(got.as_deref(), Some(text(&b["plaintext"])), "org {org_id}");
                let v = c.peek_version(Some(&blob)).unwrap().unwrap();
                assert_eq!(i64::from(v), b["version"].as_i64().unwrap());
                versions_seen.insert(v);
                total += 1;
            }
        }
    }
    assert!(total >= 190, "corpus unexpectedly small: {total}");
    assert_eq!(
        versions_seen.into_iter().collect::<Vec<_>>(),
        vec![1, 2, 3],
        "the corpus must span both rotations"
    );
}

#[tokio::test]
async fn python_blind_indexes_match_for_every_input_including_awkward_unicode() {
    let corpus = corpus();
    let mut n = 0;
    for entry in corpus["keks"].as_array().unwrap() {
        let c = cryptor_for(&entry["kek"]);
        for item in entry["blind"].as_array().unwrap() {
            let (input, want) = (text(&item["input"]), text(&item["hex"]));
            let got: String = c
                .blind_index(input)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(got, want, "blind_index({input:?}) differs from CPython");
            n += 1;
        }
    }
    assert!(n >= 1300, "{n}");
}

#[tokio::test]
async fn python_ciphertexts_are_rejected_when_tampered_or_read_under_another_org() {
    let corpus = corpus();
    let entry = &corpus["keks"][0];
    let c = cryptor_for(&entry["kek"]);
    let org = &entry["orgs"][0];
    seed(&c, org).await;
    let org_id = text(&org["org"]);
    let blob = hex(text(&org["blobs"][3]["blob_hex"]));

    let mut tx = c.store().begin();
    for i in [0usize, 1, 2, 5, 14, blob.len() - 1] {
        let mut bad = blob.clone();
        bad[i] ^= 0x01;
        let r = c.decrypt(&mut tx, org_id, Some(&bad)).await;
        assert!(r.is_err(), "flipping byte {i} must fail closed, got {r:?}");
    }
    // A different org: the rows are another org's, so there is no key at all.
    assert!(matches!(
        c.decrypt(&mut tx, "ffffffff-ffff-ffff-ffff-ffffffffffff", Some(&blob))
            .await,
        Err(CryptoError::NoDek { .. })
    ));
    // ...and even with the right key material but the wrong AAD the tag fails.
    let other_org = &entry["orgs"][1];
    seed(&c, other_org).await;
    assert!(
        c.decrypt(&mut tx, text(&other_org["org"]), Some(&blob))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn rust_uses_the_same_advisory_lock_key_as_python() {
    let corpus = corpus();
    let entry = &corpus["keks"][0];
    let python_keys: Vec<&str> = entry["advisory_lock_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect();
    let c = cryptor_for(&entry["kek"]);
    for org in entry["orgs"].as_array().unwrap() {
        let org_id = text(&org["org"]);
        let mut tx = c.store().begin();
        c.encrypt(&mut tx, org_id, Some("first write creates the key"))
            .await
            .unwrap();
        tx.commit();
        let want = format!("org_dek_rotate:{org_id}");
        assert!(
            c.store().locks_taken().contains(&want),
            "Rust must lock {want}"
        );
        assert!(
            python_keys.contains(&want.as_str()),
            "Python locked {python_keys:?}: mixed Python/Rust replicas must serialise on the SAME key"
        );
    }
}

#[tokio::test]
async fn rust_picks_the_live_version_python_left_in_the_table() {
    let corpus = corpus();
    let entry = &corpus["keks"][1];
    let c = cryptor_for(&entry["kek"]);
    let org = &entry["orgs"][0];
    seed(&c, org).await;
    let mut tx = c.store().begin();
    let blob = c
        .encrypt(
            &mut tx,
            text(&org["org"]),
            Some("written by Rust after Python's two rotations"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        c.peek_version(Some(&blob)).unwrap(),
        Some(3),
        "versions 1 and 2 are retired; 3 is current"
    );
    assert_eq!(
        c.decrypt(&mut tx, text(&org["org"]), Some(&blob))
            .await
            .unwrap()
            .unwrap(),
        "written by Rust after Python's two rotations"
    );
}
