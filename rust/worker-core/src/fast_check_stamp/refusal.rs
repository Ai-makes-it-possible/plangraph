//! Capacity outcomes transported by the check CLI and the native writer.
use super::{BUSY_EXIT, HOST_BUSY_EXIT};

/// A refusal attributed at a check admission or process boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    PoolBusy,
    NoCheckSlot,
    SlotTimeout,
    PrepareTimeout,
    CheckDeadline,
    HostBusy,
    DiskLow,
    TargetInvalid,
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
            Self::CheckDeadline => "check_execution_timeout",
            Self::HostBusy => super::HOST_BUSY,
            Self::DiskLow => "disk_capacity",
            Self::TargetInvalid => "cargo_target_unavailable",
            Self::TargetHeld => "cargo_target_held",
            Self::LeaseBusy => "cargo_lease_timeout",
        }
    }

    /// Attach detail without changing the leading disposition.
    pub fn diagnostic(self, detail: impl std::fmt::Display) -> String {
        format!("{}: {detail}", self.marker())
    }

    /// Only resource shortages that can clear without changing the setup may park a check.
    pub fn is_capacity(self) -> bool {
        matches!(
            self,
            Self::PoolBusy | Self::SlotTimeout | Self::DiskLow | Self::TargetHeld | Self::LeaseBusy
        )
    }

    /// Classify an error at the Cargo target admission boundary using its measured state.
    pub fn build_target(error: std::io::Error) -> String {
        if error.kind() == std::io::ErrorKind::StorageFull {
            Self::DiskLow.diagnostic(error)
        } else {
            // Preserve existing disk diagnostics that already identify the failed setup.
            let detail = error.to_string();
            if Self::classify(&detail).is_some() {
                detail
            } else {
                Self::TargetInvalid.diagnostic(detail)
            }
        }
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
        let (marker, detail) = first.split_once(':').unwrap_or((first, ""));
        let detail = detail.trim_start();
        match marker {
            "fast_checks_busy" => Some(Self::PoolBusy),
            "cargo pool busy" if detail.contains("none is reserved for checks") => {
                Some(Self::NoCheckSlot)
            }
            "cargo pool busy" if detail.starts_with("preparation timed out for ") => {
                Some(Self::PrepareTimeout)
            }
            "cargo pool busy" => Some(Self::PoolBusy),
            "no_check_slot" => Some(Self::NoCheckSlot),
            "check_slot_timeout" => Some(Self::SlotTimeout),
            "cargo_prepare_timeout" => Some(Self::PrepareTimeout),
            "check_execution_timeout" => Some(Self::CheckDeadline),
            super::HOST_BUSY => Some(Self::HostBusy),
            "disk_capacity" => Some(Self::DiskLow),
            "disk_low" if measured_shortage(detail) => Some(Self::DiskLow),
            "disk_low" | "cargo_target_unavailable" => Some(Self::TargetInvalid),
            "cargo_target_held" | "the run's cargo target is held by another process" => {
                Some(Self::TargetHeld)
            }
            "cargo_lease_timeout" | "CargoLeaseTimeout" | "cache lease held" => {
                Some(Self::LeaseBusy)
            }
            "cargo lease unavailable" if detail == "target busy" => Some(Self::LeaseBusy),
            "cargo lease unavailable" => Some(Self::TargetInvalid),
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
            Self::CheckDeadline => 4,
            Self::DiskLow => 77,
            Self::TargetHeld => 78,
            Self::LeaseBusy => 79,
            Self::TargetInvalid => 8,
        }
    }

    /// Decode only a known fast-check process, including legacy disk and busy reports.
    pub fn from_process(code: i32, output: &str) -> Option<Self> {
        let reports = || {
            output
                .lines()
                .rev()
                .filter_map(|line| Self::classify(line.strip_prefix("fast-checks: ")?))
        };
        match code {
            BUSY_EXIT => Some(
                reports()
                    .find(|reason| reason.exit_code() == BUSY_EXIT && *reason != Self::PoolBusy)
                    .unwrap_or(Self::PoolBusy),
            ),
            HOST_BUSY_EXIT => Some(Self::HostBusy),
            4 => reports().find(|reason| *reason == Self::CheckDeadline),
            77 => Some(
                reports()
                    .find(|reason| matches!(reason, Self::DiskLow | Self::TargetInvalid))
                    .unwrap_or(Self::DiskLow),
            ),
            78 => Some(Self::TargetHeld),
            79 => Some(
                reports()
                    .find(|reason| matches!(reason, Self::LeaseBusy | Self::TargetInvalid))
                    .unwrap_or(Self::LeaseBusy),
            ),
            8 => Some(Self::TargetInvalid),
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

/// Recognize the shortage reports emitted by both generations of disk admission.
fn measured_shortage(detail: &str) -> bool {
    if detail.starts_with("build hold on device ")
        || detail.starts_with("pinned build mount below configured floor: ")
    {
        return true;
    }
    if let Some(mounts) = detail.strip_prefix("no work mount ") {
        return mounts.trim_end_matches(')').split("; ").any(|mount| {
            mount
                .strip_suffix(" bytes free")
                .and_then(|report| report.rsplit_once(": "))
                .and_then(|(_, space)| space.split_once(" of "))
                .is_some_and(|(free, total)| {
                    free.parse::<u64>().is_ok() && total.parse::<u64>().is_ok()
                })
        });
    }
    let Some((amount, rest)) = detail.strip_prefix("need ").and_then(|s| s.split_once(' ')) else {
        return false;
    };
    amount.parse::<u64>().is_ok() && matches!(rest.split_whitespace().next(), Some("bytes" | "GiB"))
}

/// Legacy protocol codes distinguish measured shortages from broken admission setup.
#[test]
fn legacy_disk_and_lease_failures_preserve_their_wait_disposition() {
    for (code, line, expected) in [
        (77, "disk_low: need 10 bytes free", Refusal::DiskLow),
        (
            77,
            "disk_low: no work mount meets 5 GiB and 10% free (fixture: 10 of 100 bytes free)",
            Refusal::DiskLow,
        ),
        (
            77,
            "disk_low: build hold on device 7, 10 bytes free",
            Refusal::DiskLow,
        ),
        (
            77,
            "disk_low: pinned build mount below configured floor: fixture",
            Refusal::DiskLow,
        ),
        (
            77,
            "disk_low: no work mount meets 5 GiB and 10% free (fixture: work mount unavailable)",
            Refusal::TargetInvalid,
        ),
        (
            77,
            "disk_low: host fixture: missing build drives",
            Refusal::TargetInvalid,
        ),
        (
            79,
            "cargo lease unavailable: target busy",
            Refusal::LeaseBusy,
        ),
        (
            79,
            "cargo lease unavailable: read-only file system",
            Refusal::TargetInvalid,
        ),
    ] {
        let report = Refusal::cli_report(line);
        assert_eq!(Refusal::from_process(code, &report), Some(expected));
    }
    let output = concat!(
        "fast-checks: cargo pool busy: preparation timed out for fixture\n",
        "fast-checks: cargo pool busy: nothing checked; no receipt"
    );
    assert_eq!(
        Refusal::from_process(75, output),
        Some(Refusal::PrepareTimeout)
    );
}
