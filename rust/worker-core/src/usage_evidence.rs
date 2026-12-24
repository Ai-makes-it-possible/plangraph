//! Usage-limit and capacity evidence may drive a decision only while it is at most six hours old.
//! A missing, future or older measurement is unknown; reading it never makes it newer.

/// The oldest limit evidence any decision reads; a configured age may only be shorter.
pub const MAX_AGE_SECONDS: i64 = 6 * 3_600;

/// Whether evidence measured at `measured` (Unix seconds) may still be read at `now`.
pub fn is_current(measured: Option<f64>, now: f64) -> bool {
    measured.is_some_and(|at| at <= now && now - at <= MAX_AGE_SECONDS as f64)
}

/// A measurement time written as RFC 3339 in UTC (`...Z`), as Unix seconds.
pub fn utc_seconds(text: &str) -> Option<i64> {
    if !text.ends_with('Z') {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_older_than_six_hours_undated_or_future_is_unknown() {
        let now = 1_800_000_000.0;
        assert!(is_current(Some(now), now));
        assert!(is_current(Some(now - 21_600.0), now));
        for measured in [Some(now - 21_601.0), Some(now + 1.0), Some(f64::NAN), None] {
            assert!(!is_current(measured, now), "{measured:?}");
        }
        assert_eq!(utc_seconds("2027-01-15T08:00:00Z"), Some(1_800_000_000));
        for text in ["2027-01-15", "2027-01-15T08:00:00+01:00", "never"] {
            assert_eq!(utc_seconds(text), None, "{text}");
        }
    }
}
