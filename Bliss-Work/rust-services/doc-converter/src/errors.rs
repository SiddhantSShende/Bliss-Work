//! The closed set of failure codes. These — and nothing else — leave the sandbox.
//!
//! No LibreOffice stderr, path, filename or document text is ever returned or
//! logged: a hostile document controls all of it.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    Unsupported,
    TooLarge,
    Unconvertible,
    Limit,
    Timeout,
    Busy,
    Internal,
}

impl ConvertError {
    /// The wire code, also the `result` label in metrics and logs.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::TooLarge => "too_large",
            Self::Unconvertible => "unconvertible",
            Self::Limit => "limit",
            Self::Timeout => "timeout",
            Self::Busy => "busy",
            Self::Internal => "internal",
        }
    }

    pub fn status(self) -> u16 {
        match self {
            Self::Unsupported => 415,
            Self::TooLarge => 413,
            Self::Unconvertible | Self::Limit | Self::Timeout => 422,
            Self::Busy => 503,
            Self::Internal => 500,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ConvertError::*;

    #[test]
    fn codes_and_statuses_are_the_published_contract() {
        // services/doc-converter/app/errors.py and both callers' closed sets.
        let table = [
            (Unsupported, "unsupported", 415),
            (TooLarge, "too_large", 413),
            (Unconvertible, "unconvertible", 422),
            (Limit, "limit", 422),
            (Timeout, "timeout", 422),
            (Busy, "busy", 503),
            (Internal, "internal", 500),
        ];
        for (e, code, status) in table {
            assert_eq!((e.code(), e.status()), (code, status));
        }
    }
}
