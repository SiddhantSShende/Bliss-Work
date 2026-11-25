//! Which of a mail's files fit the email budget (pure logic of `app/attachments.py`; the HTTP fetch is in
//! [`crate::clients`]).
//!
//! The budget is checked against event metadata BEFORE anything is downloaded; what does not fit is named in the
//! mail rather than silently dropped.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::Value;

use crate::pyval::{py_str, truthy};

/// Bounded per-file transfer time (seconds), HTTP read/connect budget.
pub const FETCH_TIMEOUT_SECS: u64 = 30;
/// Slack over the declared size before a transfer is treated as lying.
pub const SIZE_SLACK: i64 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    pub mime: String,
    /// `None` = the declared size could not be trusted (missing, non-numeric, negative): distinct from a real 0.
    pub size_bytes: Option<i64>,
}

fn py_int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

impl Attachment {
    /// One entry off the event, or `None` if unusable. Nothing about its shape is assumed.
    pub fn from_event(raw: &Value) -> Option<Self> {
        let obj = raw.as_object()?;
        let id = obj
            .get("id")
            .filter(|v| truthy(v))
            .map(py_str)
            .unwrap_or_default();
        if id.is_empty() {
            return None;
        }
        let size = py_int(obj.get("sizeBytes")).filter(|s| *s >= 0);
        Some(Self {
            id,
            filename: obj
                .get("filename")
                .filter(|v| truthy(v))
                .map_or_else(|| "attachment".to_owned(), py_str),
            mime: obj
                .get("mime")
                .filter(|v| truthy(v))
                .map_or_else(|| "application/octet-stream".to_owned(), py_str),
            size_bytes: size,
        })
    }
}

/// Split into `(fits, skipped)`. Taken in order; one that does not fit does not stop the ones after it. A budget
/// of zero or less relays no attachments. An unknown size is let through provisionally and reserves nothing.
pub fn within_budget(
    attachments: &[Attachment],
    budget_bytes: i64,
) -> (Vec<Attachment>, Vec<Attachment>) {
    if budget_bytes <= 0 {
        return (Vec::new(), attachments.to_vec());
    }
    let mut fits = Vec::new();
    let mut skipped = Vec::new();
    let mut remaining = budget_bytes;
    for att in attachments {
        match att.size_bytes {
            None => fits.push(att.clone()),
            Some(size) if size <= remaining => {
                fits.push(att.clone());
                remaining -= size;
            }
            Some(_) => skipped.push(att.clone()),
        }
    }
    (fits, skipped)
}

/// The streaming ceiling `fetch()` applies, or `None` when the declared size no longer fits `budget_bytes`
/// (reject before a byte moves).
pub fn fetch_ceiling(attachment: &Attachment, budget_bytes: i64) -> Option<i64> {
    match attachment.size_bytes {
        Some(size) => {
            if size > budget_bytes {
                None
            } else {
                Some(size + SIZE_SLACK)
            }
        }
        None => Some(budget_bytes.max(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn att(id: &str, size: Option<i64>) -> Attachment {
        Attachment {
            id: id.into(),
            filename: format!("{id}.bin"),
            mime: "x/y".into(),
            size_bytes: size,
        }
    }

    #[test]
    fn one_oversized_file_does_not_suppress_the_ones_behind_it() {
        let (fits, skipped) = within_budget(
            &[att("a", Some(90)), att("b", Some(5)), att("c", Some(5))],
            10,
        );
        assert_eq!(
            fits.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["b", "c"]
        );
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn zero_budget_relays_nothing() {
        let (fits, skipped) = within_budget(&[att("a", Some(1))], 0);
        assert!(fits.is_empty() && skipped.len() == 1);
    }

    #[test]
    fn unknown_size_is_let_through_without_spending_the_budget() {
        let (fits, _) = within_budget(&[att("u", None), att("a", Some(10))], 10);
        assert_eq!(fits.len(), 2);
    }

    #[test]
    fn from_event_rules() {
        assert!(Attachment::from_event(&json!({"filename": "x"})).is_none());
        assert!(Attachment::from_event(&json!("nope")).is_none());
        let a = Attachment::from_event(&json!({"id": "i", "sizeBytes": -5}))
            .unwrap_or_else(|| unreachable!());
        assert_eq!(
            (a.size_bytes, a.filename.as_str(), a.mime.as_str()),
            (None, "attachment", "application/octet-stream")
        );
        let b = Attachment::from_event(&json!({"id": "i", "sizeBytes": 0}))
            .unwrap_or_else(|| unreachable!());
        assert_eq!(b.size_bytes, Some(0));
    }

    #[test]
    fn ceiling_uses_declared_size_plus_slack_or_the_remaining_budget() {
        assert_eq!(
            fetch_ceiling(&att("a", Some(100)), 1000),
            Some(100 + SIZE_SLACK)
        );
        assert_eq!(fetch_ceiling(&att("a", Some(100)), 50), None);
        assert_eq!(fetch_ceiling(&att("a", None), 700), Some(700));
    }
}
