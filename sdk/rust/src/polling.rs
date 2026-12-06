// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::Error;
use std::{
    hash::{BuildHasher, RandomState},
    time::{Duration, SystemTime},
};

pub(super) const TRANSIENT: &str = "temporary network or control-plane failure";

pub(super) fn transient(error: &Error) -> bool {
    matches!(error, Error::Refresh(TRANSIENT))
}

pub(super) fn network_error(err: reqwest::Error) -> Error {
    use std::error::Error as _;
    let mut source = err.source();
    while let Some(cause) = source {
        // hyper-rustls wraps tokio-rustls's InvalidData error inside io::Error::other.
        source = if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::InvalidData {
                return Error::Refresh("TLS or protocol failure");
            }
            io.get_ref().map(|inner| inner as &dyn std::error::Error)
        } else {
            cause.source()
        };
    }
    if err.is_connect() || err.is_timeout() || err.is_body() {
        Error::Refresh(TRANSIENT)
    } else {
        Error::Refresh("network or protocol failure")
    }
}

pub(super) fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let duration = if !value.is_empty() && value.as_bytes().iter().all(u8::is_ascii_digit) {
        Duration::from_secs(value.parse().unwrap_or(u64::MAX))
    } else {
        httpdate::parse_http_date(value)
            .ok()?
            .duration_since(now)
            .unwrap_or_default()
    };
    Some(duration.min(Duration::from_secs(86400)))
}

impl crate::models::Inner {
    pub(super) fn reschedule(&self, error: Option<&Error>) {
        let retry = self.retry_after.lock().unwrap().take();
        self.schedule.send_modify(|(failures, next)| {
            *failures = if error.is_some_and(transient) {
                failures.saturating_add(1)
            } else {
                0
            };
            *next = delay(self.config.interval, *failures, retry);
        });
    }
}

fn delay(interval: Duration, failures: u32, retry: Option<Duration>) -> Duration {
    if failures == 0 {
        return interval;
    }
    let cap = Duration::from_secs(300);
    if interval >= cap {
        return interval.max(retry.unwrap_or_default());
    }
    let ceiling = interval.saturating_mul(1 << failures.min(6)).min(cap);
    let fraction = 0.5 + (RandomState::new().hash_one(failures) % 1001) as f64 / 2000.0;
    ceiling
        .mul_f64(fraction)
        .max(interval)
        .max(retry.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_refresh_wakes_the_poller_and_clears_retry_after() {
        let client = crate::Client::builder()
            .url("http://localhost")
            .environment("dev")
            .application_id("app")
            .secret_key("key")
            .build()
            .unwrap();
        let mut receiver = client.inner.schedule.subscribe();
        *client.inner.retry_after.lock().unwrap() = Some(Duration::from_secs(3600));
        client.inner.reschedule(Some(&Error::Refresh(TRANSIENT)));
        assert!(receiver.has_changed().unwrap());
        assert_eq!(
            *receiver.borrow_and_update(),
            (1, Duration::from_secs(3600))
        );
        client.inner.reschedule(None);
        assert!(receiver.has_changed().unwrap());
        assert_eq!(*receiver.borrow_and_update(), (0, Duration::from_secs(30)));
    }

    #[test]
    fn bounded_backoff_honors_retry_after_and_resets() {
        let base = Duration::from_secs(30);
        assert_eq!(delay(base, 0, None), base);
        for _ in 0..20 {
            assert!((base..=base * 2).contains(&delay(base, 1, None)));
            assert!(delay(base, 100, None) <= Duration::from_secs(300));
        }
        assert_eq!(delay(base, 1, Some(base * 10)), base * 10);
        assert_eq!(retry_after("nonsense", SystemTime::now()), None);
        assert_eq!(
            retry_after("999999", SystemTime::now()),
            Some(Duration::from_secs(86400))
        );
        let time = SystemTime::UNIX_EPOCH;
        assert_eq!(
            retry_after("Thu, 01 Jan 1970 00:02:00 GMT", time),
            Some(Duration::from_secs(120))
        );
    }
}
