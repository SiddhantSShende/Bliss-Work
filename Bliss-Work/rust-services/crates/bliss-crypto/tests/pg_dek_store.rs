//! The Cryptor over the REAL `org_keys` table (task-svc's migrations: FORCE RLS, widened
//! `key_version`), through bliss-db transactions. Requires `--features pg-tests` and the
//! database from `crates/bliss-db/tests/run-db-tests.sh`.
#![cfg(feature = "pg-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use bliss_crypto::kek::DevKekProvider;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, CryptoError, Cryptor, DEFAULT_CACHE_TTL};
use bliss_db::{OrgId, Tenant};
use common::new_db;
use uuid::Uuid;

type PgCryptor = Cryptor<DevKekProvider, PgDekStore>;

fn org(n: u128) -> OrgId {
    OrgId::new(Uuid::from_u128(n))
}

fn cryptor() -> PgCryptor {
    // One shared KEK passphrase: "replicas" of a service share configuration.
    Cryptor::new(
        DevKekProvider::new("pg-test-passphrase", b"pg-test-salt-0123456789abcdef", 1).unwrap(),
        PgDekStore,
        BlindIndexKey::from_raw(&[b'k'; 32]).unwrap(),
        DEFAULT_CACHE_TTL,
    )
}

async fn rows(t: &common::TestDb, o: OrgId) -> Vec<(i32, bool)> {
    sqlx::query_as("SELECT key_version, retired_at IS NOT NULL FROM org_keys WHERE org_id = $1 ORDER BY key_version").bind(o.as_uuid()).fetch_all(&t.admin).await.unwrap()
}

#[tokio::test]
async fn the_org_keys_table_is_the_real_one_with_forced_rls() {
    let t = new_db().await;
    let db = t.db(2).await;
    db.require_forced_rls(&["org_keys", "tasks"]).await.unwrap();
    let ty: String = sqlx::query_scalar("SELECT data_type FROM information_schema.columns WHERE table_name = 'org_keys' AND column_name = 'key_version'").fetch_one(&t.admin).await.unwrap();
    assert_eq!(ty, "integer", "migration 020 widened smallint -> integer");
}

#[tokio::test]
async fn first_write_creates_and_commits_a_key_and_the_cache_survives_row_deletion_until_purged() {
    let t = new_db().await;
    let (db, c, o) = (t.db(2).await, cryptor(), org(1));
    let id = o.to_string();

    let mut tx = db.begin(o).await.unwrap();
    let blob = c
        .encrypt(&mut tx, &id, Some("hello"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rows(&t, o).await,
        vec![],
        "uncommitted: invisible to other connections"
    );
    tx.commit().await.unwrap();
    assert_eq!(rows(&t, o).await, vec![(1, false)]);

    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&blob))
            .await
            .unwrap()
            .as_deref(),
        Some("hello")
    );
    tx.commit().await.unwrap();

    // Crypto-shred: delete the rows. The in-process copy still works until purged (as in Python).
    sqlx::query("DELETE FROM org_keys WHERE org_id = $1")
        .bind(o.as_uuid())
        .execute(&t.admin)
        .await
        .unwrap();
    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&blob))
            .await
            .unwrap()
            .as_deref(),
        Some("hello")
    );
    c.purge_org(&id);
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&blob)).await.unwrap_err(),
        CryptoError::NoDek {
            org: id.clone(),
            version: 1
        }
    );
}

#[tokio::test]
async fn a_rolled_back_transaction_leaves_no_key_row_and_no_cached_key() {
    let t = new_db().await;
    let (db, c, o) = (t.db(2).await, cryptor(), org(2));
    let id = o.to_string();

    let mut tx = db.begin(o).await.unwrap();
    let orphan = c
        .encrypt(&mut tx, &id, Some("under a key that will not exist"))
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(rows(&t, o).await, vec![]);

    let mut tx = db.begin(o).await.unwrap();
    let good = c
        .encrypt(&mut tx, &id, Some("fine"))
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&good))
            .await
            .unwrap()
            .as_deref(),
        Some("fine")
    );
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&orphan)).await.unwrap_err(),
        CryptoError::DecryptFailed,
        "the phantom key was NOT reused"
    );
}

#[tokio::test]
async fn row_level_security_applies_to_org_keys_so_one_tenant_cannot_touch_anothers_keys() {
    let t = new_db().await;
    let (db, c) = (t.db(2).await, cryptor());
    let (a, b) = (org(10), org(11));

    // Tenant B's key exists.
    let mut tx = db.begin(b).await.unwrap();
    let blob_b = c
        .encrypt(&mut tx, &b.to_string(), Some("b's secret"))
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    c.purge_org(&b.to_string());

    // Under tenant A's scope, B's key row is invisible...
    let mut tx = db.begin(a).await.unwrap();
    assert_eq!(
        c.decrypt(&mut tx, &b.to_string(), Some(&blob_b))
            .await
            .unwrap_err(),
        CryptoError::NoDek {
            org: b.to_string(),
            version: 1
        }
    );
    // ...and creating a key FOR B inside A's transaction is refused by the policy's WITH CHECK.
    let e = c
        .encrypt(&mut tx, &org(12).to_string(), Some("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, CryptoError::Store(s) if s.to_string().contains("row-level security")),
        "{e}"
    );
}

#[tokio::test]
async fn rotation_in_the_real_table_is_lazy_and_marks_the_old_row_retired() {
    let t = new_db().await;
    let (db, c, o) = (t.db(2).await, cryptor(), org(3));
    let id = o.to_string();
    let mut tx = db.begin(o).await.unwrap();
    let old = c.encrypt(&mut tx, &id, Some("old")).await.unwrap().unwrap();
    tx.commit().await.unwrap();

    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(c.rotate_dek(&mut tx, &id).await.unwrap(), (1, 2));
    tx.commit().await.unwrap();
    assert_eq!(rows(&t, o).await, vec![(1, true), (2, false)]);

    let mut tx = db.begin(o).await.unwrap();
    let new = c.encrypt(&mut tx, &id, Some("new")).await.unwrap().unwrap();
    assert_eq!(
        (
            c.peek_version(Some(&old)).unwrap(),
            c.peek_version(Some(&new)).unwrap()
        ),
        (Some(1), Some(2))
    );
    assert_eq!(
        c.decrypt(&mut tx, &id, Some(&old))
            .await
            .unwrap()
            .as_deref(),
        Some("old")
    );

    // A rolled-back rotation changes nothing.
    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(c.rotate_dek(&mut tx, &id).await.unwrap(), (2, 3));
    tx.rollback().await.unwrap();
    assert_eq!(rows(&t, o).await, vec![(1, true), (2, false)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_replicas_racing_for_the_first_key_serialise_on_the_real_advisory_lock() {
    let t = new_db().await;
    let (db_a, db_b) = (t.db(2).await, t.db(2).await); // two pools = two replicas
    let (ca, cb) = (Arc::new(cryptor()), Arc::new(cryptor()));
    let o = org(20);
    let id = o.to_string();

    let (id_a, ca2) = (id.clone(), ca.clone());
    let a = tokio::spawn(async move {
        let mut tx = db_a.begin(o).await.unwrap();
        let blob = ca2
            .encrypt(&mut tx, &id_a, Some("from A"))
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await; // hold the lock; B arrives meanwhile
        tx.commit().await.unwrap();
        blob
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (id_b, cb2) = (id.clone(), cb.clone());
    let b = tokio::spawn(async move {
        let mut tx = db_b.begin(o).await.unwrap();
        let blob = cb2
            .encrypt(&mut tx, &id_b, Some("from B"))
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        blob
    });
    let (blob_a, blob_b) = (a.await.unwrap(), b.await.unwrap());
    assert_eq!(
        rows(&t, o).await,
        vec![(1, false)],
        "exactly one version-1 row"
    );

    let db = t.db(2).await;
    let reader = cryptor();
    let mut tx = db.begin(o).await.unwrap();
    assert_eq!(
        reader
            .decrypt(&mut tx, &id, Some(&blob_a))
            .await
            .unwrap()
            .as_deref(),
        Some("from A")
    );
    assert_eq!(
        reader
            .decrypt(&mut tx, &id, Some(&blob_b))
            .await
            .unwrap()
            .as_deref(),
        Some("from B"),
        "B adopted A's key instead of stranding its data"
    );
}

#[tokio::test]
async fn rust_takes_the_same_advisory_lock_key_python_takes() {
    let t = new_db().await;
    let (db, c, o) = (t.db(2).await, cryptor(), org(30));
    let id = o.to_string();
    let mut tx = db.begin(o).await.unwrap();
    c.encrypt(&mut tx, &id, Some("x")).await.unwrap(); // generate_dek locks the org
    // From ANOTHER connection: the Python key (hashtext of the same string) must now be held...
    let try_python_key: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1))")
        .bind(format!("org_dek_rotate:{id}"))
        .fetch_one(&t.admin)
        .await
        .unwrap();
    assert!(
        !try_python_key,
        "the lock Rust took is the one Python's hashtext('org_dek_rotate:<org>') names"
    );
    // ...while an unrelated org's key is free.
    let other: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1))")
        .bind(format!("org_dek_rotate:{}", org(31)))
        .fetch_one(&t.admin)
        .await
        .unwrap();
    assert!(other);
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn rows_and_ciphertext_written_by_the_real_python_cryptor_are_readable_through_the_real_table()
 {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("data/python_generated.json")).unwrap();
    let entry = &corpus["keks"][0];
    let kek = &entry["kek"];
    let t = new_db().await;
    let db = t.db(2).await;
    let provider = DevKekProvider::new(
        kek["passphrase"].as_str().unwrap(),
        kek["salt"].as_str().unwrap().as_bytes(),
        kek["version"].as_i64().unwrap(),
    )
    .unwrap();
    let c = Cryptor::new(
        provider,
        PgDekStore,
        BlindIndexKey::from_secret(kek["blind_index_secret"].as_str().unwrap()),
        DEFAULT_CACHE_TTL,
    );

    let hex = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let mut checked = 0;
    for o in entry["orgs"].as_array().unwrap() {
        let id = o["org"].as_str().unwrap();
        let Ok(org_id) = OrgId::parse(id) else {
            continue;
        }; // the non-UUID org id is covered by the in-memory interop test
        for r in o["rows"].as_array().unwrap() {
            // seeded as a superuser, exactly what a Python service would have left in its table
            sqlx::query("INSERT INTO org_keys (org_id, key_version, wrapped_dek, retired_at) VALUES ($1, $2, $3, CASE WHEN $4 THEN now() END)")
                .bind(org_id.as_uuid())
                .bind(i32::try_from(r["version"].as_i64().unwrap()).unwrap())
                .bind(hex(r["wrapped_hex"].as_str().unwrap()))
                .bind(r["retired"].as_bool().unwrap())
                .execute(&t.admin)
                .await
                .unwrap();
        }
        let mut tx = db.begin(Tenant::new(org_id)).await.unwrap();
        for b in o["blobs"].as_array().unwrap() {
            let got = c
                .decrypt(&mut tx, id, Some(&hex(b["blob_hex"].as_str().unwrap())))
                .await
                .unwrap();
            assert_eq!(got.as_deref(), b["plaintext"].as_str(), "org {id}");
            checked += 1;
        }
        // and Rust picks up Python's live (non-retired) version for new writes
        let blob = c
            .encrypt(&mut tx, id, Some("rust after python"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.peek_version(Some(&blob)).unwrap(), Some(3));
        tx.commit().await.unwrap();
    }
    let expected: usize = entry["orgs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| OrgId::parse(o["org"].as_str().unwrap()).is_ok())
        .map(|o| o["blobs"].as_array().unwrap().len())
        .sum();
    assert!(expected >= 40, "corpus unexpectedly small: {expected}");
    assert_eq!(
        checked, expected,
        "every Python ciphertext for a UUID-shaped org must have been decrypted"
    );
}
