use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureClass {
    Permanent,
    Transient,
}

#[derive(Clone, Debug)]
pub struct RetryPolicy {
    pub initial: Duration,
    pub maximum: Duration,
}

impl RetryPolicy {
    pub fn new(initial: Duration, maximum: Duration) -> Self {
        Self { initial, maximum }
    }

    pub fn delay(&self, consecutive_failures: u32) -> Duration {
        if consecutive_failures == 0 {
            return self.initial;
        }
        let shift = consecutive_failures.min(20);
        let millis = self.initial.as_millis().saturating_mul(1u128 << shift);
        Duration::from_millis(millis.min(self.maximum.as_millis()) as u64)
    }

    pub fn reset() -> Self {
        Self::new(Duration::from_secs(1), Duration::from_secs(30))
    }
}

pub fn classify_postgres_error(sqlstate: Option<&str>) -> FailureClass {
    match sqlstate {
        Some(state) if state.starts_with("22") || state.starts_with("23") => {
            FailureClass::Permanent
        }
        _ => FailureClass::Transient,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_bounded_and_doubles() {
        let policy = RetryPolicy::new(Duration::from_millis(500), Duration::from_secs(30));
        assert_eq!(policy.delay(0), Duration::from_millis(500));
        assert_eq!(policy.delay(1), Duration::from_millis(1000));
        assert_eq!(policy.delay(20), Duration::from_secs(30));
    }

    #[test]
    fn postgres_data_and_integrity_errors_are_permanent() {
        assert_eq!(
            classify_postgres_error(Some("22000")),
            FailureClass::Permanent
        );
        assert_eq!(
            classify_postgres_error(Some("23P01")),
            FailureClass::Permanent
        );
        assert_eq!(
            classify_postgres_error(Some("08006")),
            FailureClass::Transient
        );
        assert_eq!(classify_postgres_error(None), FailureClass::Transient);
    }
}
