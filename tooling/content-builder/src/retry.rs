//! Retry with exponential backoff for Curated API calls and object store PUTs.

use crate::client::ApiError;
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total tries, including the first one.
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub sleep: fn(Duration),
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 6,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            sleep: std::thread::sleep,
        }
    }
}

impl RetryPolicy {
    /// Delay before retry number `retry` (1-based): 1 s, 2 s, 4 s, ... capped at `max_delay`.
    pub fn delay(&self, retry: u32) -> Duration {
        let factor = 1u32 << retry.saturating_sub(1).min(16);
        self.base_delay.saturating_mul(factor).min(self.max_delay)
    }
}

/// A failed step after retries: what was being done, how many tries it took, and the last error.
#[derive(Debug)]
pub struct StepError {
    pub step: String,
    pub attempts: u32,
    pub source: ApiError,
}

impl std::fmt::Display for StepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tries = if self.attempts > 1 {
            format!(" after {} attempts", self.attempts)
        } else {
            String::new()
        };
        if self.source.status() == Some(524) {
            write!(
                f,
                "{step} failed{tries}: HTTP 524 from Cloudflare, the Curated API did not answer \
within about 100 seconds. This is a server-side timeout, not a problem with your connection or \
upload settings. Run the same command again: objects that already reached Curated are skipped. \
If it keeps failing at this step, send this message to Curated support.",
                step = self.step
            )
        } else {
            write!(f, "{}{tries}: {}", self.step, self.source)
        }
    }
}

impl std::error::Error for StepError {}

/// Run `op` until it succeeds, fails with an error that is not worth retrying, or uses up
/// `policy.max_attempts`. Each retry is announced on stderr with the step name.
pub fn with_retry<T>(
    policy: &RetryPolicy,
    step: &str,
    mut op: impl FnMut() -> Result<T, ApiError>,
) -> Result<T, StepError> {
    let max = policy.max_attempts.max(1);
    let mut attempt = 1;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if attempt < max && e.is_retryable() => {
                let delay = policy.delay(attempt);
                eprintln!(
                    "{step}: {}; retrying in {}s (attempt {}/{max})",
                    e.short(),
                    delay.as_secs_f64(),
                    attempt + 1
                );
                (policy.sleep)(delay);
                attempt += 1;
            }
            Err(source) => {
                return Err(StepError {
                    step: step.to_string(),
                    attempts: attempt,
                    source,
                })
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn no_sleep_policy() -> RetryPolicy {
    RetryPolicy {
        sleep: |_| {},
        ..RetryPolicy::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn status(code: u16) -> ApiError {
        ApiError::Status {
            status: code,
            message: "error code: 524".into(),
        }
    }

    #[test]
    fn delays_double_and_cap() {
        let p = RetryPolicy::default();
        let secs: Vec<u64> = (1..=7).map(|r| p.delay(r).as_secs()).collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn retries_5xx_and_524_then_succeeds() {
        let calls = Cell::new(0);
        let out = with_retry(&no_sleep_policy(), "checking objects", || {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => Err(status(524)),
                2 => Err(status(503)),
                3 => Err(status(429)),
                _ => Ok(7),
            }
        })
        .unwrap();
        assert_eq!(out, 7);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn does_not_retry_client_errors() {
        let calls = Cell::new(0);
        let err = with_retry(
            &no_sleep_policy(),
            "registering the build",
            || -> Result<(), _> {
                calls.set(calls.get() + 1);
                Err(status(400))
            },
        )
        .unwrap_err();
        assert_eq!(calls.get(), 1);
        assert_eq!(err.attempts, 1);
        assert_eq!(
            err.to_string(),
            "registering the build: HTTP 400: error code: 524"
        );
    }

    #[test]
    fn gives_up_after_max_attempts_with_clear_524_message() {
        let calls = Cell::new(0);
        let err = with_retry(
            &no_sleep_policy(),
            "checking which objects Curated already has",
            || -> Result<(), _> {
                calls.set(calls.get() + 1);
                Err(status(524))
            },
        )
        .unwrap_err();
        assert_eq!(calls.get(), 6);
        let msg = err.to_string();
        assert!(
            msg.starts_with(
                "checking which objects Curated already has failed after 6 attempts: HTTP 524"
            ),
            "{msg}"
        );
        assert!(msg.contains("100 seconds"), "{msg}");
        assert!(!msg.to_lowercase().contains("concurrency"), "{msg}");
    }
}
