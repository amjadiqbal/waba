use std::time::Duration;

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

/// When and how long to wait before trying a request again.
///
/// Only [retryable](crate::Error::is_retryable) failures are retried: rate limits, throttling,
/// Meta's temporary errors and 5xx, and transport errors. Waits grow exponentially with full
/// jitter, and a `Retry-After` header from Meta wins when it is longer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Retries after the first attempt. `0` turns retries off.
    pub max_retries: u32,
    /// The first wait.
    pub base_delay: Duration,
    /// The longest single wait.
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_retries: 3, base_delay: Duration::from_millis(500), max_delay: Duration::from_secs(30) }
    }
}

impl RetryPolicy {
    /// No retries.
    pub const NONE: Self = Self { max_retries: 0, base_delay: Duration::ZERO, max_delay: Duration::ZERO };

    /// The wait before retry number `attempt` (1-based).
    pub fn delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let exp = self.base_delay.saturating_mul(2u32.saturating_pow(attempt.saturating_sub(1))).min(self.max_delay);
        let jittered = if exp.is_zero() {
            Duration::ZERO
        } else {
            let millis = u64::try_from(exp.as_millis()).unwrap_or(u64::MAX);
            Duration::from_millis(millis / 2 + random() % (millis - millis / 2 + 1))
        };
        match retry_after {
            Some(after) if after > jittered => after.min(self.max_delay.max(after)),
            _ => jittered,
        }
    }
}

/// A random number from the standard library's per-process hash seed; enough for jitter.
fn random() -> u64 {
    RandomState::new().hash_one(std::time::Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_and_cap() {
        let policy = RetryPolicy {
            max_retries: 5,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(400),
        };
        let first = policy.delay(1, None);
        assert!(first >= Duration::from_millis(50) && first <= Duration::from_millis(100));
        let late = policy.delay(10, None);
        assert!(late <= Duration::from_millis(400));
        assert_eq!(policy.delay(1, Some(Duration::from_secs(2))), Duration::from_secs(2));
        assert_eq!(RetryPolicy::NONE.delay(1, None), Duration::ZERO);
    }
}
