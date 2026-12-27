//! Resource admission shared by placement callers. Measurements and time are supplied by callers.
mod decide;
mod demand;
mod hysteresis;
pub mod learn;
pub mod ledger;
pub mod live;
mod readiness;
mod reading;
pub mod release;
pub mod shadow;

pub use decide::{decide, Choice, Policy, Refusal, Request, Reservation};
pub use demand::{Demand, RunClass};
pub use hysteresis::Watermarks;
pub(crate) use readiness::placement_capabilities;
pub use readiness::{check_host_ready, host_ready_age, Capabilities, HostReadyError};
pub use reading::HostReading;

/// Apply admission's age limit to a host reading at the time it is consumed.
pub fn reading_age(now: u64, ts: u64) -> Result<(), String> {
    reading::age(now, ts, "reading", reading::MAX_AGE_S)
}

#[cfg(test)]
mod tests;
