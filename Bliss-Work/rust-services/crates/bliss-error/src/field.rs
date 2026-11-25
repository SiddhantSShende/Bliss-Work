//! One entry of `error.details.fields`, in pydantic v2 / FastAPI shape:
//! `{"type","loc","msg","input"[,"ctx"]}` (no `url`, as FastAPI emits it).

use serde_json::{Map, Value, json};

/// A location segment: a field name, or an index (`["body", 1]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loc {
    Key(String),
    Index(u64),
}

impl From<&str> for Loc {
    fn from(s: &str) -> Self {
        Self::Key(s.to_owned())
    }
}

impl From<u64> for Loc {
    fn from(i: u64) -> Self {
        Self::Index(i)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldError {
    /// pydantic's error type, e.g. `missing`, `int_parsing`, `string_too_short`.
    pub kind: String,
    pub loc: Vec<Loc>,
    pub msg: String,
    /// The offending input exactly as received (pydantic echoes it).
    pub input: Value,
    pub ctx: Option<Map<String, Value>>,
}

impl FieldError {
    pub fn new(kind: &str, loc: Vec<Loc>, msg: impl Into<String>, input: Value) -> Self {
        Self {
            kind: kind.to_owned(),
            loc,
            msg: msg.into(),
            input,
            ctx: None,
        }
    }

    pub fn with_ctx(mut self, ctx: Map<String, Value>) -> Self {
        self.ctx = Some(ctx);
        self
    }

    pub(crate) fn to_json(&self) -> Value {
        let loc: Vec<Value> = self
            .loc
            .iter()
            .map(|l| match l {
                Loc::Key(k) => json!(k),
                Loc::Index(i) => json!(i),
            })
            .collect();
        let mut m = Map::new();
        m.insert("type".into(), json!(self.kind));
        m.insert("loc".into(), Value::Array(loc));
        m.insert("msg".into(), json!(self.msg));
        m.insert("input".into(), self.input.clone());
        if let Some(c) = &self.ctx {
            m.insert("ctx".into(), Value::Object(c.clone()));
        }
        Value::Object(m)
    }
}
