pub use web_time::Instant;

pub trait Clock {
    fn now(&self) -> Instant;
}

#[cfg(any(test, feature = "test-support"))]
pub use tests::*;

#[cfg(any(test, feature = "test-support"))]
mod tests {
    use super::*;
    use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
    use parking_lot::Mutex;
    use std::time::Duration;

    pub struct TestClock(Mutex<TestClockState>);

    struct TestClockState {
        now: Instant,
        utc_now: ZonedDateTime,
    }

    impl TestClock {
        pub fn new() -> Self {
            const START_TIME: &str = "2025-07-01T23:59:58-00:00";
            let date_time: Timestamp = START_TIME.parse().unwrap();
            let utc = date_time.to_zoned_datetime(TimeZone::UTC);
            Self(Mutex::new(TestClockState {
                now: Instant::now(),
                utc_now: utc,
            }))
        }

        pub fn set_utc_now(&self, now: ZonedDateTime) {
            let mut state = self.0.lock();
            state.utc_now = now;
        }

        pub fn advance(&self, duration: Duration) {
            let mut state = self.0.lock();
            state.now += duration;
            state.utc_now += duration;
        }
    }

    impl Default for TestClock {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            self.0.lock().now
        }
    }
}
