//! Pack LibreOffice's per-sheet CSV exports into the `sheets` artifact.
//!
//! The artifact is plain text only: sheet names and cell text AS DISPLAYED. No
//! formatting, formulas, macros or links can be carried by it.
//!
//! ```text
//! {"sheets": [{"name": str, "csv": str, "totalRows": int, "truncated": bool}], "moreSheets": bool}
//! ```
//!
//! The output is byte-identical to Python's `json.dumps(..., ensure_ascii=False)`
//! (default `", "` / `": "` separators), because the artifact is cached and
//! compared by callers as an opaque blob.

use std::fs::File;
use std::path::Path;

use crate::config::Config;
use crate::errors::ConvertError;
use crate::pycsv::{ReadError, Reader, write_record};
use crate::pyquirks::py_json_str;

pub struct Packed {
    pub csv: String,
    pub total_rows: u64,
    pub truncated: bool,
}

/// Re-serialize the first rows/cols of one CSV; count every row.
pub fn pack_reader(rd: impl std::io::Read, cfg: &Config) -> Result<Packed, ConvertError> {
    let mut out = String::new();
    let mut total: u64 = 0;
    let mut truncated = false;
    let mut reader = Reader::new(rd, cfg.sheet_max_bytes);
    loop {
        match reader.next_record() {
            Ok(None) => break,
            Ok(Some(mut row)) => {
                total += 1;
                if total <= cfg.sheet_max_rows as u64 {
                    if row.len() > cfg.sheet_max_cols {
                        truncated = true;
                        row.truncate(cfg.sheet_max_cols);
                    }
                    write_record(&mut out, &row);
                } else {
                    truncated = true;
                }
            }
            Err(ReadError::Csv) => return Err(ConvertError::Unconvertible),
            // Python would surface an OSError here as a generic Exception -> internal.
            Err(ReadError::Io(_)) => return Err(ConvertError::Internal),
        }
    }
    Ok(Packed {
        csv: out,
        total_rows: total,
        truncated,
    })
}

fn pack_sheet(path: &Path, cfg: &Config) -> Result<Packed, ConvertError> {
    let f = File::open(path).map_err(|_| ConvertError::Internal)?;
    pack_reader(f, cfg)
}

/// `sheets` is `(display name, csv path)` in workbook order.
pub fn build_artifact(
    sheets: &[(String, std::path::PathBuf)],
    cfg: &Config,
) -> Result<Vec<u8>, ConvertError> {
    if sheets.is_empty() {
        return Err(ConvertError::Unconvertible);
    }
    let mut body = String::from("{\"sheets\": [");
    for (i, (name, path)) in sheets.iter().take(cfg.sheet_max_sheets).enumerate() {
        let p = pack_sheet(path, cfg)?;
        if i > 0 {
            body.push_str(", ");
        }
        body.push_str("{\"name\": ");
        py_json_str(&name.chars().take(255).collect::<String>(), &mut body);
        body.push_str(", \"csv\": ");
        py_json_str(&p.csv, &mut body);
        body.push_str(&format!(
            ", \"totalRows\": {}, \"truncated\": {}}}",
            p.total_rows, p.truncated
        ));
    }
    body.push_str(if sheets.len() > cfg.sheet_max_sheets {
        "], \"moreSheets\": true}"
    } else {
        "], \"moreSheets\": false}"
    });
    if body.len() > cfg.sheet_max_bytes {
        return Err(ConvertError::Limit);
    }
    Ok(body.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::{Cursor, Write};

    fn cfg() -> Config {
        Config::from_lookup(|_| None).unwrap()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/data/python_vectors.json"))
            .expect("vectors parse")
    }

    /// Compare one `[input_hex, packed_text, total_rows, truncated, error_code]` row.
    fn check(row: &Value, cfg: &Config, what: &str) {
        let input = hex(row[0].as_str().unwrap());
        let got = pack_reader(Cursor::new(input.clone()), cfg);
        match row[4].as_str() {
            Some(code) => assert_eq!(got.err().map(|e| e.code()), Some(code), "{what}: {input:?}"),
            None => {
                let p = got.unwrap_or_else(|e| panic!("{what}: {input:?}: unexpected {e:?}"));
                assert_eq!(p.csv, row[1].as_str().unwrap(), "{what}: csv for {input:?}");
                assert_eq!(
                    p.total_rows,
                    row[2].as_u64().unwrap(),
                    "{what}: totalRows for {input:?}"
                );
                assert_eq!(
                    p.truncated,
                    row[3].as_bool().unwrap(),
                    "{what}: truncated for {input:?}"
                );
            }
        }
    }

    #[test]
    fn matches_cpython_on_every_default_case() {
        let v = vectors();
        let rows = v["pack_default"].as_array().unwrap();
        assert!(rows.len() > 400);
        for row in rows {
            check(row, &cfg(), "default");
        }
    }

    #[test]
    fn matches_cpython_when_rows_cols_and_field_limits_bite() {
        let v = vectors();
        let l = &v["pack_limits"];
        let mut c = cfg();
        c.sheet_max_rows = l["max_rows"].as_u64().unwrap() as usize;
        c.sheet_max_cols = l["max_cols"].as_u64().unwrap() as usize;
        c.sheet_max_bytes = l["max_bytes"].as_u64().unwrap() as usize;
        for row in l["cases"].as_array().unwrap() {
            check(row, &c, "limits");
        }
    }

    #[test]
    fn whole_artifact_matches_cpython_byte_for_byte() {
        let v = vectors();
        for case in v["artifact"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let mut sheets = Vec::new();
            for (i, s) in case["sheets"].as_array().unwrap().iter().enumerate() {
                let p = dir.path().join(format!("s{i}.csv"));
                std::fs::File::create(&p)
                    .unwrap()
                    .write_all(&hex(s[1].as_str().unwrap()))
                    .unwrap();
                sheets.push((s[0].as_str().unwrap().to_owned(), p));
            }
            let mut c = cfg();
            c.sheet_max_sheets = case["max_sheets"].as_u64().unwrap() as usize;
            c.sheet_max_bytes = case["max_bytes"].as_u64().unwrap() as usize;
            let got = build_artifact(&sheets, &c);
            match (case["result"][0].as_str(), case["result"][1].as_str()) {
                (Some(want), _) => assert_eq!(String::from_utf8(got.unwrap()).unwrap(), want),
                (None, Some(code)) => assert_eq!(got.err().map(|e| e.code()), Some(code)),
                _ => unreachable!(),
            }
        }
    }
}
