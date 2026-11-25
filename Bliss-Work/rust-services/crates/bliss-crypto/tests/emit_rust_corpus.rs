//! Rust -> Python: produce the corpus the REAL Python `Cryptor` must be able to read.
//! Ignored in a normal `cargo test`; `tests/interop/run-interop.sh` runs it, then has the
//! production Python image verify the result (`tests/interop/verify_rust_corpus.py`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test code

use std::collections::BTreeSet;
use std::time::Duration;

use bliss_crypto::kek::DevKekProvider;
use bliss_crypto::store::memory::MemoryDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor};
use serde_json::{Value, json};

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tokio::test]
#[ignore = "emits tests/data/rust_generated.json; run via tests/interop/run-interop.sh"]
async fn emit_rust_corpus() {
    let py: Value = serde_json::from_str(include_str!("data/python_generated.json")).unwrap();
    let mut keks = Vec::new();
    for entry in py["keks"].as_array().unwrap() {
        let kek = &entry["kek"];
        let s = |k: &str| kek[k].as_str().unwrap().to_owned();
        // Different passphrases from the Python corpus, so this exercises Argon2id both ways.
        let rust_kek = json!({
            "id": format!("rust-{}", s("id")), "passphrase": format!("rust-side-{}", s("passphrase")), "salt": format!("rust-side-{}", s("salt")),
            "version": kek["version"], "blind_index_secret": format!("rust-side-{}", s("blind_index_secret")),
        });
        let provider = DevKekProvider::new(
            rust_kek["passphrase"].as_str().unwrap(),
            rust_kek["salt"].as_str().unwrap().as_bytes(),
            rust_kek["version"].as_i64().unwrap(),
        )
        .unwrap();
        let c = Cryptor::new(
            provider,
            MemoryDekStore::new(),
            BlindIndexKey::from_secret(rust_kek["blind_index_secret"].as_str().unwrap()),
            Duration::from_secs(300),
        );

        let plaintexts: BTreeSet<String> = entry["orgs"][0]["blobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["plaintext"].as_str().unwrap().to_owned())
            .collect();
        let blind: Vec<Value> = entry["blind"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                let input = b["input"].as_str().unwrap();
                json!({"input": input, "hex": hexs(&c.blind_index(input))})
            })
            .collect();

        let mut orgs = Vec::new();
        for org in entry["orgs"].as_array().unwrap() {
            let org_id = org["org"].as_str().unwrap();
            let mut blobs = Vec::new();
            for round in 0..3 {
                let mut tx = c.store().begin();
                if round > 0 {
                    c.rotate_dek(&mut tx, org_id).await.unwrap();
                }
                for p in &plaintexts {
                    let blob = c.encrypt(&mut tx, org_id, Some(p)).await.unwrap().unwrap();
                    blobs.push(json!({"plaintext": p, "blob_hex": hexs(&blob), "version": c.peek_version(Some(&blob)).unwrap().unwrap()}));
                }
                tx.commit();
            }
            let rows: Vec<Value> = c.store().export(org_id).into_iter().map(|(v, retired, w)| json!({"version": v, "retired": retired, "wrapped_hex": hexs(&w)})).collect();
            orgs.push(json!({"org": org_id, "rows": rows, "blobs": blobs}));
        }
        keks.push(json!({"kek": rust_kek, "orgs": orgs, "blind": blind}));
    }
    let out = json!({"_source": {"generator": "bliss-crypto tests/emit_rust_corpus.rs", "rustc": "1.100.0"}, "keks": keks});
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/rust_generated.json"
    );
    std::fs::write(path, serde_json::to_string_pretty(&out).unwrap()).unwrap();
}
