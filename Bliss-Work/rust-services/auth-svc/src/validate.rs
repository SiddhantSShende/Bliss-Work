//! Request-body validation producing FastAPI/pydantic-v2 shaped 422 errors (type, loc, msg; auth-svc's handler
//! drops `input` and `ctx`), in declaration order, collecting every field error like pydantic does.
//!
//! * [`Fields::parse`]: JSON object body. An empty/absent body for a required body is `missing` at `["body"]`; invalid JSON is
//!   `json_invalid` at `["body", <offset>]` (`JSON decode error`); a non-object is `model_attributes_type`.
//! * String rules: `string_type` (`Input should be a valid string`), `string_too_short`
//!   (`String should have at least N character(s)`), `string_too_long` (`String should have at most N characters`).
//! * [`email`] approximates `email-validator` (pydantic `EmailStr`): exactly one `@`, non-empty local part <= 64 characters
//!   without whitespace or further `@`, a dotted domain of valid labels, the domain lower-cased in the normalised result.
//!   Rejection TEXT after `value is not a valid email address:` is approximated (REQUESTS/migration doc, "Differences").
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Map, Value};

use crate::error::{ApiErr, FieldIssue};

pub struct Fields {
    object: Map<String, Value>,
    errors: Vec<FieldIssue>,
    /// Location prefix of every error (`["body"]`, or `["body", "stepUp"]` for a nested model).
    prefix: Vec<&'static str>,
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "character" } else { "characters" }
}

/// Parse an optional JSON body: `Ok(None)` for an empty body.
pub fn parse_optional(bytes: &[u8]) -> Result<Option<Map<String, Value>>, ApiErr> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(o)) => Ok(Some(o)),
        Ok(_) => Err(ApiErr::validation(vec![FieldIssue::new(
            "model_attributes_type",
            &["body"],
            "Input should be a valid dictionary or object to extract fields from",
        )])),
        Err(e) => Err(json_invalid(&e)),
    }
}

fn json_invalid(e: &serde_json::Error) -> ApiErr {
    let mut issue = FieldIssue::new("json_invalid", &["body"], "JSON decode error");
    issue
        .loc
        .push(Value::from(e.column().saturating_sub(1) as u64));
    ApiErr::validation(vec![issue])
}

impl Fields {
    /// A REQUIRED body.
    pub fn parse(bytes: &[u8]) -> Result<Self, ApiErr> {
        match parse_optional(bytes)? {
            Some(object) => Ok(Self {
                object,
                errors: Vec::new(),
                prefix: vec!["body"],
            }),
            None => Err(ApiErr::validation(vec![FieldIssue::new(
                "missing",
                &["body"],
                "Field required",
            )])),
        }
    }

    pub fn from_object(object: Map<String, Value>) -> Self {
        Self {
            object,
            errors: Vec::new(),
            prefix: vec!["body"],
        }
    }

    /// A nested model: errors are located at `prefix + field`.
    pub fn nested(object: Map<String, Value>, prefix: &[&'static str]) -> Self {
        Self {
            object,
            errors: Vec::new(),
            prefix: prefix.to_vec(),
        }
    }

    fn issue(&self, kind: &str, name: &str, msg: impl Into<String>) -> FieldIssue {
        let mut loc: Vec<&str> = self.prefix.clone();
        loc.push(name);
        FieldIssue::new(kind, &loc, msg)
    }

    /// Take the accumulated errors (to merge a nested model's errors into its parent).
    pub fn take_errors(self) -> Vec<FieldIssue> {
        self.errors
    }

    pub fn has(&self, name: &str) -> bool {
        self.object.contains_key(name)
    }

    pub fn raw(&self, name: &str) -> Option<&Value> {
        self.object.get(name)
    }

    fn string_checked(
        &mut self,
        name: &str,
        value: &Value,
        min: usize,
        max: usize,
    ) -> Option<String> {
        let Some(s) = value.as_str() else {
            let e = self.issue("string_type", name, "Input should be a valid string");
            self.errors.push(e);
            return None;
        };
        let n = s.chars().count();
        if n < min {
            let e = self.issue(
                "string_too_short",
                name,
                format!("String should have at least {min} {}", plural(min)),
            );
            self.errors.push(e);
            return None;
        }
        if n > max {
            let e = self.issue(
                "string_too_long",
                name,
                format!("String should have at most {max} {}", plural(max)),
            );
            self.errors.push(e);
            return None;
        }
        Some(s.to_owned())
    }

    /// `str = Field(min_length=min, max_length=max)`.
    pub fn str_req(&mut self, name: &str, min: usize, max: usize) -> Option<String> {
        match self.object.get(name).cloned() {
            None => {
                let e = self.issue("missing", name, "Field required");
                self.errors.push(e);
                None
            }
            Some(v) => self.string_checked(name, &v, min, max),
        }
    }

    /// A display name: `Annotated[str, StringConstraints(strip_whitespace=True), AfterValidator(no_control_chars),
    /// Field(min_length=min, max_length=max)]` (schemas_core.py `_NameStr`). Whitespace is trimmed BEFORE the length check
    /// (pydantic-core trims with Rust's `str::trim`, as here), so `"   "` is `string_too_short`, not a one-character name; the
    /// trimmed value is what is returned and stored. A Unicode `Cc` character (NUL, newline, tab...) anywhere inside is a
    /// `value_error`, reported only when the length rules passed (the after-validator runs last).
    pub fn str_req_name(&mut self, name: &str, min: usize, max: usize) -> Option<String> {
        match self.object.get(name).cloned() {
            None => {
                let e = self.issue("missing", name, "Field required");
                self.errors.push(e);
                None
            }
            Some(v) => {
                let Some(raw) = v.as_str() else {
                    let e = self.issue("string_type", name, "Input should be a valid string");
                    self.errors.push(e);
                    return None;
                };
                let trimmed = Value::String(raw.trim().to_owned());
                let checked = self.string_checked(name, &trimmed, min, max)?;
                if checked.chars().any(char::is_control) {
                    let e = self.issue(
                        "value_error",
                        name,
                        "Value error, must not contain control characters",
                    );
                    self.errors.push(e);
                    return None;
                }
                Some(checked)
            }
        }
    }

    /// `str | None = Field(default=None, ...)`: absent or null is `None`.
    pub fn str_opt(&mut self, name: &str, min: usize, max: usize) -> Option<String> {
        match self.object.get(name).cloned() {
            None | Some(Value::Null) => None,
            Some(v) => self.string_checked(name, &v, min, max),
        }
    }

    /// `EmailStr` (required).
    pub fn email_req(&mut self, name: &str) -> Option<String> {
        let Some(value) = self.object.get(name).cloned() else {
            self.errors.push(FieldIssue::body_missing(name));
            return None;
        };
        let Some(s) = value.as_str() else {
            self.errors.push(FieldIssue::new(
                "string_type",
                &["body", name],
                "Input should be a valid string",
            ));
            return None;
        };
        match email(pydantic_email_input(s)) {
            Ok(normalised) => Some(normalised),
            Err(reason) => {
                self.errors.push(FieldIssue::new(
                    "value_error",
                    &["body", name],
                    format!("value is not a valid email address: {reason}"),
                ));
                None
            }
        }
    }

    /// Record an arbitrary error (custom validators).
    pub fn push(&mut self, issue: FieldIssue) {
        self.errors.push(issue);
    }

    pub fn finish(self) -> Result<(), ApiErr> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiErr::validation(self.errors))
        }
    }

    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }
}

/// `email_validator.SPECIAL_USE_DOMAIN_NAMES` (2.2.0): refused as the domain of an address, as a name or a parent of one.
const SPECIAL_USE_DOMAINS: [&str; 6] = ["arpa", "invalid", "local", "localhost", "onion", "test"];

/// What pydantic's `EmailStr` hands to email-validator: a `Name <addr>` form (`([\w ]*?) *<(.*)> *`, full match, no newline in
/// the address) is reduced to `addr`, then surrounding whitespace is stripped. So `" ada@acme.io\n"` and
/// `"Ada <ada@acme.io>"` are accepted as `ada@acme.io`.
fn pydantic_email_input(raw: &str) -> &str {
    let inner = (|| {
        let t = raw.trim_end_matches(' ');
        let body = t.strip_suffix('>')?;
        let lt = body.find('<')?;
        let (name, addr) = (&body[..lt], &body[lt + 1..]);
        let name_ok = name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ' ');
        (name_ok && !addr.contains('\n')).then_some(addr)
    })();
    // Python's str.strip() also strips U+001C..U+001F, which Rust's White_Space does not.
    inner
        .unwrap_or(raw)
        .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// `email-validator` approximation. Returns the normalised address (domain lower-cased).
pub fn email(input: &str) -> Result<String, &'static str> {
    let Some((local, domain)) = input.rsplit_once('@') else {
        return Err("An email address must have an @-sign.");
    };
    if local.is_empty() {
        return Err("There must be something before the @-sign.");
    }
    if local.chars().count() > 64 {
        return Err("The email address is too long before the @-sign.");
    }
    if local.contains('@') || local.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The email address contains invalid characters before the @-sign.");
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return Err("An email address cannot have a period immediately after the @-sign.");
    }
    if domain.is_empty() {
        return Err("There must be something after the @-sign.");
    }
    let domain = domain.to_lowercase();
    if !domain.contains('.') {
        return Err("The part after the @-sign is not valid. It should have a period.");
    }
    // email-validator's SPECIAL_USE_DOMAIN_NAMES: the name itself or any subdomain of it.
    if SPECIAL_USE_DOMAINS
        .iter()
        .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
    {
        return Err(
            "The part after the @-sign is a special-use or reserved name that cannot be used with email.",
        );
    }
    if domain
        .rsplit('.')
        .next()
        .is_some_and(|tld| !tld.is_empty() && tld.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(
            "The part after the @-sign is not valid. It is not within a valid top-level domain.",
        );
    }
    for label in domain.split('.') {
        let valid = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_alphanumeric() || c == '-');
        if !valid {
            return Err("The part after the @-sign contains invalid characters.");
        }
        // "two letters followed by two dashes", except Punycode (`xn--`).
        let b = label.as_bytes();
        if b.len() >= 4
            && b[0].is_ascii_alphabetic()
            && b[1].is_ascii_alphabetic()
            && &b[2..4] == b"--"
            && !label.starts_with("xn--")
        {
            return Err(
                "An email address cannot have two letters followed by two dashes immediately after the @-sign or after a period, except Punycode.",
            );
        }
    }
    if domain.len() > 253 {
        return Err("The email address is too long after the @-sign.");
    }
    Ok(format!("{local}@{domain}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_accepts_and_normalises() {
        assert_eq!(
            email("Alice@Example.COM").as_deref(),
            Ok("Alice@example.com")
        );
        assert!(email("no-at.example.com").is_err());
        assert!(email("a@b").is_err());
        assert!(email("a b@c.com").is_err());
        assert!(email("@c.com").is_err());
        assert!(email("a@-c.com").is_err());
    }

    #[test]
    fn errors_are_collected_in_declaration_order() {
        let mut f = Fields::parse(br#"{"password": ""}"#).expect("object");
        let _ = f.email_req("email");
        let _ = f.str_req("password", 1, 256);
        let err = f.finish().unwrap_err();
        let body = err.body("");
        let fields = body["error"]["details"]["fields"]
            .as_array()
            .expect("fields");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0]["type"], "missing");
        assert_eq!(fields[1]["type"], "string_too_short");
        assert_eq!(fields[1]["msg"], "String should have at least 1 character");
    }

    #[test]
    fn empty_and_invalid_bodies() {
        assert!(Fields::parse(b"").is_err());
        assert!(parse_optional(b"").expect("ok").is_none());
        assert!(parse_optional(b"[1]").is_err());
        assert!(parse_optional(b"{bad").is_err());
    }
}
