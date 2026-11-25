//! No database needed: the Rust ledger checksum must equal the one the Python services
//! compute, for EVERY real migration file in the repo. A difference would make a mixed
//! Python/Rust fleet re-run migrations that Python already recorded.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use bliss_db::migrate::{checksum, read_text};

fn services_dir() -> PathBuf {
    // crates/bliss-db -> rust-services -> project root; in the toolchain container
    // (BLISS_MOUNT_SERVICES=1) the legacy tree is mounted at /services.
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidates = [here.join("../../../services"), PathBuf::from("/services")];
    candidates.into_iter().find(|p| p.join("task-svc/migrations").is_dir()).unwrap_or_else(|| {
        panic!("the legacy services/ tree is not visible: run with BLISS_MOUNT_SERVICES=1 (tools/dev/cargo.sh mounts it read-only at /services)")
    })
}

#[test]
fn rust_ledger_checksums_equal_pythons_for_every_real_migration_file() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("data/py_migration_checksums.json")).unwrap();
    let table = reference["checksums"].as_object().unwrap();
    assert!(
        table.len() >= 150,
        "reference unexpectedly small: {}",
        table.len()
    );
    let root = services_dir();
    let mut checked = 0;
    for (rel, want) in table {
        let bytes = std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let text = read_text(&bytes).unwrap_or_else(|| panic!("{rel} is not valid UTF-8"));
        assert_eq!(&checksum(&text), want.as_str().unwrap(), "{rel}");
        checked += 1;
    }
    assert_eq!(checked, table.len());
}

#[test]
fn the_reference_covers_every_migration_file_currently_in_the_tree() {
    // A new migration added after the reference was generated must be noticed, not skipped.
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("data/py_migration_checksums.json")).unwrap();
    let table = reference["checksums"].as_object().unwrap();
    let root = services_dir();
    let mut on_disk = Vec::new();
    for svc in std::fs::read_dir(&root).unwrap().filter_map(Result::ok) {
        let m = svc.path().join("migrations");
        if let Ok(rd) = std::fs::read_dir(&m) {
            for f in rd
                .filter_map(Result::ok)
                .filter(|f| f.path().extension().is_some_and(|x| x == "sql"))
            {
                on_disk.push(format!(
                    "{}/migrations/{}",
                    svc.file_name().to_string_lossy(),
                    f.file_name().to_string_lossy()
                ));
            }
        }
    }
    let missing: Vec<_> = on_disk
        .iter()
        .filter(|f| !table.contains_key(f.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "regenerate tests/data/py_migration_checksums.json (tests/gen_py_migration_checksums.py): {missing:?}"
    );
}
