//! Pre-checks that run BEFORE LibreOffice starts. Nothing here inflates data.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;
use zip::result::ZipError;

use crate::config::Config;
use crate::errors::ConvertError;
use crate::spec::Spec;

pub fn check_magic(path: &Path, spec: &Spec) -> Result<(), ConvertError> {
    let mut f = File::open(path).map_err(|_| ConvertError::Internal)?;
    let mut head = vec![0u8; spec.magic.len()];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ConvertError::Internal),
        }
    }
    // A file shorter than the magic simply does not match it.
    if head[..n] == *spec.magic {
        Ok(())
    } else {
        Err(ConvertError::Unsupported)
    }
}

/// Reject zip bombs from the central directory alone.
///
/// Opening the archive reads only the directory, so the declared sizes are
/// inspected without decompressing a byte. Declared sizes can lie, which is why the
/// cgroup memory limit, the tmpfs size and RLIMIT_FSIZE exist as well.
pub fn check_zip(path: &Path, cfg: &Config) -> Result<(), ConvertError> {
    let file = File::open(path).map_err(|_| ConvertError::Internal)?;
    let mut archive = ZipArchive::new(file).map_err(|e| match e {
        ZipError::Io(_) => ConvertError::Internal,
        _ => ConvertError::Unconvertible,
    })?;
    check_entries(&mut archive, cfg)
}

fn check_entries<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    cfg: &Config,
) -> Result<(), ConvertError> {
    const ONE_MIB: u64 = 1024 * 1024;
    if archive.len() as u64 > cfg.zip_max_entries {
        return Err(ConvertError::Limit);
    }
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|_| ConvertError::Unconvertible)?;
        if entry.encrypted() {
            // entry-level encryption
            return Err(ConvertError::Unconvertible);
        }
        let (size, packed) = (entry.size(), entry.compressed_size());
        total = total.saturating_add(size);
        if total > cfg.zip_max_uncompressed {
            return Err(ConvertError::Limit);
        }
        if packed == 0 {
            if size > ONE_MIB {
                return Err(ConvertError::Limit);
            }
        } else if size > ONE_MIB
            && u128::from(size) > u128::from(cfg.zip_max_ratio) * u128::from(packed)
        {
            return Err(ConvertError::Limit);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::lookup;
    use std::io::Write;

    fn cfg() -> Config {
        Config::from_lookup(|_| None).unwrap()
    }

    fn write(dir: &tempfile::TempDir, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.path().join("in.bin");
        File::create(&p).unwrap().write_all(bytes).unwrap();
        p
    }

    /// A zip built in memory: (name, data, deflate?).
    fn zip(entries: &[(&str, Vec<u8>)], deflate: bool) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let method = if deflate {
                zip::CompressionMethod::Deflated
            } else {
                zip::CompressionMethod::Stored
            };
            let opts = zip::write::SimpleFileOptions::default().compression_method(method);
            for (name, data) in entries {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn magic_must_match_the_kind_exactly() {
        let d = tempfile::tempdir().unwrap();
        let ole = write(&d, &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0]);
        assert_eq!(check_magic(&ole, lookup("doc").unwrap()), Ok(()));
        assert_eq!(
            check_magic(&ole, lookup("docx").unwrap()),
            Err(ConvertError::Unsupported)
        );
        let zipf = write(&d, b"PK\x03\x04rest");
        assert_eq!(check_magic(&zipf, lookup("xlsx").unwrap()), Ok(()));
        assert_eq!(
            check_magic(&zipf, lookup("xls").unwrap()),
            Err(ConvertError::Unsupported)
        );
        let short = write(&d, b"PK");
        assert_eq!(
            check_magic(&short, lookup("docx").unwrap()),
            Err(ConvertError::Unsupported)
        );
        let empty = write(&d, b"");
        assert_eq!(
            check_magic(&empty, lookup("docx").unwrap()),
            Err(ConvertError::Unsupported)
        );
        let exe = write(&d, b"MZ\x90\x00");
        assert_eq!(
            check_magic(&exe, lookup("doc").unwrap()),
            Err(ConvertError::Unsupported)
        );
    }

    #[test]
    fn an_ordinary_zip_passes() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            &d,
            &zip(&[("word/document.xml", b"<x/>".repeat(1000))], true),
        );
        assert_eq!(check_zip(&p, &cfg()), Ok(()));
    }

    #[test]
    fn a_zip_bomb_by_ratio_is_a_limit_error_without_inflating() {
        let d = tempfile::tempdir().unwrap();
        let bomb = zip(&[("word/document.xml", vec![0u8; 8 * 1024 * 1024])], true);
        assert!(
            bomb.len() < 100 * 1024,
            "fixture must be tiny: {}",
            bomb.len()
        );
        let p = write(&d, &bomb);
        assert_eq!(check_zip(&p, &cfg()), Err(ConvertError::Limit));
    }

    #[test]
    fn small_highly_compressible_entries_are_allowed() {
        // The ratio rule only applies above 1 MiB, so a tiny zeros file is fine.
        let d = tempfile::tempdir().unwrap();
        let p = write(&d, &zip(&[("a", vec![0u8; 512 * 1024])], true));
        assert_eq!(check_zip(&p, &cfg()), Ok(()));
    }

    #[test]
    fn too_many_entries_is_a_limit_error() {
        let d = tempfile::tempdir().unwrap();
        let entries: Vec<(String, Vec<u8>)> =
            (0..20_001).map(|i| (format!("e{i}"), vec![])).collect();
        let refs: Vec<(&str, Vec<u8>)> = entries
            .iter()
            .map(|(n, v)| (n.as_str(), v.clone()))
            .collect();
        let p = write(&d, &zip(&refs, false));
        assert_eq!(check_zip(&p, &cfg()), Err(ConvertError::Limit));
    }

    #[test]
    fn total_uncompressed_size_is_capped() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            &d,
            &zip(&[("a", vec![1u8; 4096]), ("b", vec![2u8; 4096])], false),
        );
        let mut c = cfg();
        c.zip_max_uncompressed = 8000;
        assert_eq!(check_zip(&p, &c), Err(ConvertError::Limit));
        c.zip_max_uncompressed = 8192;
        assert_eq!(check_zip(&p, &c), Ok(()));
    }

    #[test]
    fn the_encrypted_flag_in_the_central_directory_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mut raw = zip(&[("word/document.xml", b"<x/>".repeat(100))], true);
        let cd = raw.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        raw[cd + 8] |= 0x01; // general-purpose bit 0
        let p = write(&d, &raw);
        assert_eq!(check_zip(&p, &cfg()), Err(ConvertError::Unconvertible));
    }

    #[test]
    fn garbage_that_starts_like_a_zip_is_unconvertible() {
        let d = tempfile::tempdir().unwrap();
        for body in [
            b"PK\x03\x04".to_vec(),
            [b"PK\x03\x04".as_slice(), &[0xAB; 4096]].concat(),
            b"PK\x03\x04truncated".to_vec(),
        ] {
            let p = write(&d, &body);
            assert_eq!(
                check_zip(&p, &cfg()),
                Err(ConvertError::Unconvertible),
                "{:?}",
                &body[..8]
            );
        }
    }
}
