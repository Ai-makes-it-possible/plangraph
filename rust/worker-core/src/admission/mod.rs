//! Resource admission shared by placement callers. Measurements and time are supplied by callers.
mod decide;
mod demand;
mod hysteresis;
pub mod learn;
pub mod ledger;
mod readiness;
mod reading;
pub mod shadow;
pub mod source;
mod start_cpu;

pub use decide::{decide, Choice, Policy, Refusal, Request, Reservation};
pub use demand::{Demand, RunClass};
pub use hysteresis::Watermarks;
pub(crate) use readiness::host_ready_time;
pub use readiness::{check_host_ready, host_ready_age, Capabilities, HostReadyError};
pub use reading::HostReading;
pub use start_cpu::{StartCpuLimits, StartCpuRefusal, CPU_LOAD, CPU_SHORT};

/// The legacy writer-place refusal and its stable receipt code.
pub const NO_WRITER_PLACE: &str = "no_writer_place";

/// Return the resource code at the start of a writer capacity refusal.
pub fn writer_capacity_reason(message: &str) -> Option<&'static str> {
    [NO_WRITER_PLACE, CPU_SHORT, CPU_LOAD]
        .into_iter()
        .find(|code| {
            message
                .strip_prefix(code)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
        })
}

/// Apply admission's age limit to a host reading at the time it is consumed.
pub fn reading_age(now: u64, ts: u64) -> Result<(), String> {
    reading::age(now, ts, "reading", reading::MAX_AGE_S)
}

#[cfg(test)]
mod tests;
