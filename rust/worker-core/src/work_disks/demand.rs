//! The free space a drive keeps for work that starts on it. Every number of the rule is here.
//! Sizes are decimal bytes.
use crate::disk_runtime::DiskSpace;

/// Free space that stays after a start.
pub const FLOOR_BYTES: u64 = 40_000_000_000;
/// Room for the work that starts.
pub const START_BYTES: u64 = 20_000_000_000;
/// Room for each writer that already runs on the drive and has not built yet.
pub const UNBUILT_WRITER_BYTES: u64 = 20_000_000_000;
/// The share of a drive that bounds the demand of a start, and the disk alarm's high-water mark.
pub const HIGH_WATER_FREE_PERCENT: u8 = 15;

/// The free bytes a drive of `total` bytes needs before it takes a start beside `unbuilt_writers`.
/// No drive is asked for more than `percent` of itself, so the demand grows with the drive's size
/// without a step.
pub fn start_demand(total: u64, unbuilt_writers: usize, percent: u8) -> u64 {
    let writers = u64::try_from(unbuilt_writers).unwrap_or(u64::MAX);
    let demand = UNBUILT_WRITER_BYTES
        .saturating_mul(writers)
        .saturating_add(FLOOR_BYTES + START_BYTES);
    demand.min(DiskSpace { free: 0, total }.required_free(0, percent))
}

/// The free share a mount list keeps beside the byte floor of each drive.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FreeShare {
    /// A percentage counts as it stands.
    Set(u8),
    /// The default percentage for the start of a new writer asks for no more than a start does.
    NewWriter(u8),
}

impl FreeShare {
    /// The percentage this share names.
    pub(crate) fn percent(self) -> u8 {
        match self {
            Self::Set(percent) | Self::NewWriter(percent) => percent,
        }
    }

    /// The free bytes admission keeps on `space`, whose place in the list has the floor `floor`.
    pub(crate) fn required_free(self, space: DiskSpace, floor: u64) -> u64 {
        match self {
            Self::Set(percent) => space.required_free(floor, percent),
            Self::NewWriter(percent) => floor.max(start_demand(space.total, 0, percent)),
        }
    }

    /// Whether admission takes this drive.
    pub(crate) fn admits(self, space: DiskSpace, floor: u64) -> bool {
        space.total > 0 && space.free >= self.required_free(space, floor)
    }

    /// The part of a refusal that says how full a drive is, and what was asked where the
    /// demand is a byte count rather than the share itself.
    pub(crate) fn shortage(self, space: DiskSpace, floor: u64) -> String {
        let asked = self.required_free(space, floor);
        match self {
            Self::NewWriter(percent) if asked != space.required_free(floor, percent) => {
                gigabytes(space.free, asked)
            }
            _ => format!("{} of {} bytes free", space.free, space.total),
        }
    }

    /// Whether a shortage on `space` was measured against the start demand of a new writer
    /// instead of the share itself.
    pub(crate) fn asks_by_demand(self, space: DiskSpace, floor: u64) -> bool {
        match self {
            Self::Set(_) => false,
            Self::NewWriter(percent) => {
                self.required_free(space, floor) != space.required_free(floor, percent)
            }
        }
    }

    /// The rule of a drive without a generated policy, as the head of a refusal names it;
    /// `demand` where a drive was refused by the start demand, which the share does not state.
    pub(crate) fn rule(self, demand: bool) -> String {
        if demand {
            "meets 5 GiB and the free space a new writer asks for".into()
        } else {
            format!("meets 5 GiB and {}% free", self.percent())
        }
    }
}

/// Free and asked sizes in whole GB, the free size rounded down and the demand up.
pub(crate) fn gigabytes(free: u64, asked: u64) -> String {
    const GB: u64 = 1_000_000_000;
    format!("{} GB free, {} GB asked", free / GB, asked.div_ceil(GB))
}
