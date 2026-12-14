//! Weekly coverage of recorded seat flags in completed Keeper reviews.
use chrono::{DateTime, Days, NaiveDate, Utc, Weekday};
use serde_json::{json, Value};

pub(super) struct WeeklySeats {
    start: NaiveDate,
    end: NaiveDate,
    review_closes: usize,
    seats_missing: usize,
    unknown: usize,
    unknown_time: usize,
}

impl WeeklySeats {
    /// Use the last completed Monday-to-Monday week at the snapshot timestamp.
    pub(super) fn new(as_of: DateTime<Utc>) -> Self {
        let end = as_of.date_naive().week(Weekday::Mon).first_day();
        Self {
            start: end - Days::new(7),
            end,
            review_closes: 0,
            seats_missing: 0,
            unknown: 0,
            unknown_time: 0,
        }
    }

    /// Count a completed review event once, using its recorded close flags.
    pub(super) fn observe(&mut self, time: Option<DateTime<Utc>>, payload: Option<&str>) {
        let Some(date) = time.map(|time| time.date_naive()) else {
            self.unknown_time += 1;
            return;
        };
        if !(self.start..self.end).contains(&date) {
            return;
        }
        self.review_closes += 1;
        match payload.and_then(recorded_missing_seats) {
            Some(true) => self.seats_missing += 1,
            Some(false) => {}
            None => self.unknown += 1,
        }
    }

    /// Include the sample size and expose incomplete flag data.
    pub(super) fn report(&self) -> Value {
        let complete = self.unknown == 0 && self.unknown_time == 0;
        let share = (self.review_closes != 0 && complete)
            .then(|| self.seats_missing as f64 / self.review_closes as f64);
        json!({
            "since": self.start.to_string(), "until": self.end.to_string(),
            "review_closes": self.review_closes, "seats_missing": self.seats_missing,
            "unknown": self.unknown, "unknown_time": self.unknown_time, "share": share,
        })
    }
}

/// A well-formed review payload either carries a seat flag or has no seat flag recorded.
fn recorded_missing_seats(payload: &str) -> Option<bool> {
    let payload: Value = serde_json::from_str(payload).ok()?;
    let flags = payload.as_object()?.get("flags");
    let Some(flags) = flags else {
        return Some(false);
    };
    flags
        .as_object()?
        .get("seats_missing")
        .map_or(Some(false), |flag| flag.as_object().map(|_| true))
}
