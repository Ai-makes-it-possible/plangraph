//! Capacity outcomes transported by the check CLI and the native writer.
use super::{BUSY_EXIT, HOST_BUSY_EXIT};

/// A refusal attributed at a check admission or process boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    PoolBusy,
    NoCheckSlot,
    SlotTimeout,
    PrepareTimeout,
    HostBusy,
    DiskLow,
    TargetHeld,
    LeaseBusy,
}

impl Refusal {
    /// The fixed first-line marker used in diagnostics and saved waits.
    pub fn marker(self) -> &'static str {
        match self {
            Self::PoolBusy => "fast_checks_busy",
            Self::NoCheckSlot => "no_check_slot",
            Self::SlotTimeout => "check_slot_timeout",
            Self::PrepareTimeout => "cargo_prepare_timeout",
            Self::HostBusy => super::HOST_BUSY,
            Self::DiskLow => "disk_low",
            Self::TargetHeld => "cargo_target_held",
            Self::LeaseBusy => "cargo_lease_timeout",
        }
    }

    /// Attach detail without changing the leading disposition.
    pub fn diagnostic(self, detail: impl std::fmt::Display) -> String {
        format!("{}: {detail}", self.marker())
    }

    /// Finish the CLI report with its own diagnostic after any captured detail.
    pub fn cli_report(error: &str) -> String {
        if let Some((summary, detail)) = error
            .split_once('\n')
            .filter(|_| Self::classify(error).is_some_and(|reason| reason.exit_code() == BUSY_EXIT))
        {
            format!("{detail}\nfast-checks: {summary}")
        } else {
            format!("fast-checks: {error}")
        }
    }

    /// Classify the first line of a diagnostic emitted by an admission boundary.
    pub fn classify(error: &str) -> Option<Self> {
        let first = error.lines().next()?;
        let (marker, _) = first.split_once(':').unwrap_or((first, ""));
        match marker {
            "fast_checks_busy" | "cargo pool busy" => Some(Self::PoolBusy),
            "no_check_slot" => Some(Self::NoCheckSlot),
            "check_slot_timeout" => Some(Self::SlotTimeout),
            "cargo_prepare_timeout" => Some(Self::PrepareTimeout),
            super::HOST_BUSY => Some(Self::HostBusy),
            "disk_low" => Some(Self::DiskLow),
            "cargo_target_held" | "the run's cargo target is held by another process" => {
                Some(Self::TargetHeld)
            }
            "cargo_lease_timeout"
            | "cargo lease unavailable"
            | "CargoLeaseTimeout"
            | "cache lease held" => Some(Self::LeaseBusy),
            _ => None,
        }
    }

    /// Preserve the refusal when the check CLI crosses a subprocess boundary.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::PoolBusy | Self::NoCheckSlot | Self::SlotTimeout | Self::PrepareTimeout => {
                BUSY_EXIT
            }
            Self::HostBusy => HOST_BUSY_EXIT,
            Self::DiskLow => 77,
            Self::TargetHeld => 78,
            Self::LeaseBusy => 79,
        }
    }

    /// Use the CLI's diagnostic only to refine an already-confirmed busy exit.
    pub fn from_process(code: i32, output: &str) -> Option<Self> {
        match code {
            BUSY_EXIT => Some(
                output
                    .lines()
                    .rev()
                    .filter_map(|line| Self::classify(line.strip_prefix("fast-checks: ")?))
                    .find(|reason| reason.exit_code() == BUSY_EXIT)
                    .unwrap_or(Self::PoolBusy),
            ),
            HOST_BUSY_EXIT => Some(Self::HostBusy),
            77 => Some(Self::DiskLow),
            78 => Some(Self::TargetHeld),
            79 => Some(Self::LeaseBusy),
            _ => None,
        }
    }

    /// Preserve capacity attribution while labeling an admission or lint step.
    pub fn label(label: &str, error: &str) -> String {
        if let Some(reason) = Self::classify(error) {
            reason.diagnostic(format_args!("{label}: {error}"))
        } else {
            format!("{label}: {error}")
        }
    }
}
