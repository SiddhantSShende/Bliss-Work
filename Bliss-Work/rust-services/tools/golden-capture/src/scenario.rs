//! Scenario files: one HTTP request to send, described exactly.
//!
//! ```json
//! {
//!   "name": "convert_docx_ok",
//!   "description": "A valid DOCX becomes a PDF",
//!   "profile": "default",
//!   "rules": "../rules/convert-pdf.json",
//!   "request": {
//!     "method": "POST",
//!     "target": "/convert?kind=docx",
//!     "headers": [["Content-Length", "auto"]],
//!     "body": {"file": "../fixtures/fixture.docx"}
//!   }
//! }
//! ```
//!
//! `Content-Length: auto` is replaced by the real body length. `raw_head` replaces
//! the whole request head (request line + headers + blank line) with literal bytes,
//! for probing malformed framing that an HTTP client library would normalize away.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ScenarioError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("scenario `{name}`: {why}")]
    Invalid { name: String, why: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Which target pair/URL to run against (see the parity runner's config).
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Equivalence rules for the parity comparison, relative to this file.
    #[serde(default)]
    pub rules: Option<PathBuf>,
    pub request: RequestSpec,
    /// Fire several copies at once. Which copy wins a race is not deterministic, so
    /// instead of pairing responses the runner requires each listed status to be
    /// observed on BOTH implementations and compares one representative per status.
    #[serde(default)]
    pub concurrent: Option<Concurrent>,
    /// Directory the scenario file lives in; relative paths resolve against it.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Concurrent {
    pub copies: usize,
    pub require_statuses: Vec<u16>,
}

fn default_profile() -> String {
    "default".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestSpec {
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default = "default_target")]
    pub target: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Option<BodySpec>,
    /// Advertise the headers but do not transmit the body (e.g. an oversized
    /// declared length that the server must refuse without reading).
    #[serde(default = "yes")]
    pub send_body: bool,
    /// Literal request head, replacing request line + headers. Must end in a blank line.
    #[serde(default)]
    pub raw_head: Option<String>,
}

fn default_method() -> String {
    "GET".into()
}
fn default_target() -> String {
    "/".into()
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum BodySpec {
    File { file: PathBuf },
    Text { text: String },
    Base64 { base64: String },
    Repeat { repeat: Repeat },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    pub byte: u8,
    pub count: usize,
    /// Optional literal prefix before the repeated bytes (e.g. a magic number).
    #[serde(default)]
    pub prefix_hex: String,
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Self, ScenarioError> {
        let text = std::fs::read_to_string(path).map_err(|source| ScenarioError::Io {
            path: path.to_owned(),
            source,
        })?;
        let mut s: Scenario =
            serde_json::from_str(&text).map_err(|source| ScenarioError::Json {
                path: path.to_owned(),
                source,
            })?;
        s.dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        s.validate()?;
        Ok(s)
    }

    /// Load every `*.json` in `dir` (sorted by file name), skipping nothing silently.
    pub fn load_dir(dir: &Path) -> Result<Vec<Self>, ScenarioError> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|source| ScenarioError::Io {
                path: dir.to_owned(),
                source,
            })?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        files.iter().map(|p| Self::load(p)).collect()
    }

    fn validate(&self) -> Result<(), ScenarioError> {
        let bad = |why: &str| ScenarioError::Invalid {
            name: self.name.clone(),
            why: why.to_owned(),
        };
        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(bad(
                "name must be non-empty [A-Za-z0-9_-] (it becomes a file name)",
            ));
        }
        if let Some(c) = &self.concurrent
            && (!(2..=64).contains(&c.copies) || c.require_statuses.is_empty())
        {
            return Err(bad(
                "concurrent needs 2..=64 copies and at least one required status",
            ));
        }
        if let Some(raw) = &self.request.raw_head {
            if !raw.ends_with("\r\n\r\n") {
                return Err(bad("raw_head must end with a blank line (\\r\\n\\r\\n)"));
            }
            if !self.request.headers.is_empty() {
                return Err(bad("raw_head and headers are mutually exclusive"));
            }
        }
        Ok(())
    }

    /// The body bytes this scenario sends (empty when none).
    pub fn body_bytes(&self) -> Result<Vec<u8>, ScenarioError> {
        let bad = |why: String| ScenarioError::Invalid {
            name: self.name.clone(),
            why,
        };
        Ok(match &self.request.body {
            None => Vec::new(),
            Some(BodySpec::File { file }) => {
                let p = self.dir.join(file);
                std::fs::read(&p).map_err(|source| ScenarioError::Io { path: p, source })?
            }
            Some(BodySpec::Text { text }) => text.clone().into_bytes(),
            Some(BodySpec::Base64 { base64 }) => base64::engine::general_purpose::STANDARD
                .decode(base64)
                .map_err(|e| bad(format!("bad base64 body: {e}")))?,
            Some(BodySpec::Repeat { repeat }) => {
                let mut out = decode_hex(&repeat.prefix_hex).map_err(bad)?;
                out.resize(out.len() + repeat.count, repeat.byte);
                out
            }
        })
    }

    /// Absolute path of the rules file, if the scenario names one.
    pub fn rules_path(&self) -> Option<PathBuf> {
        self.rules.as_ref().map(|r| self.dir.join(r))
    }
}

fn decode_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("prefix_hex has odd length".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("bad prefix_hex: {e}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Scenario {
        let mut s: Scenario = serde_json::from_str(json).unwrap();
        s.validate().unwrap();
        s.dir = PathBuf::from(".");
        s
    }

    #[test]
    fn defaults_and_body_variants() {
        let s = parse(r#"{"name":"a","request":{}}"#);
        assert_eq!(
            (
                s.request.method.as_str(),
                s.request.target.as_str(),
                s.profile.as_str()
            ),
            ("GET", "/", "default")
        );
        assert!(s.body_bytes().unwrap().is_empty());

        let s = parse(r#"{"name":"a","request":{"body":{"text":"hi"}}}"#);
        assert_eq!(s.body_bytes().unwrap(), b"hi");
        let s = parse(r#"{"name":"a","request":{"body":{"base64":"aGk="}}}"#);
        assert_eq!(s.body_bytes().unwrap(), b"hi");
        let s = parse(
            r#"{"name":"a","request":{"body":{"repeat":{"byte":0,"count":3,"prefix_hex":"504b0304"}}}}"#,
        );
        assert_eq!(s.body_bytes().unwrap(), [0x50, 0x4b, 3, 4, 0, 0, 0]);
    }

    #[test]
    fn invalid_scenarios_are_rejected() {
        let s: Scenario = serde_json::from_str(r#"{"name":"bad name","request":{}}"#).unwrap();
        assert!(s.validate().is_err());
        let s: Scenario =
            serde_json::from_str(r#"{"name":"a","request":{"raw_head":"GET / HTTP/1.1\r\n"}}"#)
                .unwrap();
        assert!(s.validate().is_err(), "raw_head without blank line");
        let s: Scenario = serde_json::from_str(
            r#"{"name":"a","request":{"raw_head":"GET / HTTP/1.1\r\n\r\n","headers":[["a","b"]]}}"#,
        )
        .unwrap();
        assert!(s.validate().is_err(), "raw_head + headers");
        assert!(serde_json::from_str::<Scenario>(r#"{"name":"a","request":{},"typo":1}"#).is_err());
    }
}
