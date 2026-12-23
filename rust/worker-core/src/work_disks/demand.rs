//! The free space a drive keeps for work that starts on it. Every number of the rule is here.
//! Sizes are decimal bytes.
use crate::disk_runtime::DiskSpace;

/// Free space that stays after a start.
pub const FLOOR_BYTES: u64 = 40_000_000_000;
/// Room for the work that starts.
pub const START_BYTES: u64 = 20_000_000_000;
/// Room for each writer that already runs on the drive and has not built yet.
pub const UNBUILT_WRITER_BYTES: u64 = 20_000_000_000;
/// Below this size a share of the drive is the upper bound of the demand.
pub const SMALL_DRIVE_BYTES: u64 = 400_000_000_000;
/// The share that bounds a start on a small drive, and the disk alarm's high-water mark.
pub const HIGH_WATER_FREE_PERCENT: u8 = 15;

/// The free bytes a drive of `total` bytes needs before it takes a start beside `unbuilt_writers`.
/// A drive smaller than [`SMALL_DRIVE_BYTES`] is never asked for more than `percent` of itself.
pub fn start_demand(total: u64, unbuilt_writers: usize, percent: u8) -> u64 {
    let writers = u64::try_from(unbuilt_writers).unwrap_or(u64::MAX);
    let demand = UNBUILT_WRITER_BYTES
        .saturating_mul(writers)
        .saturating_add(FLOOR_BYTES + START_BYTES);
    if total < SMALL_DRIVE_BYTES {
        demand.min(DiskSpace { free: 0, total }.required_free(0, percent))
    } else {
        demand
    }
}

/// The free share a mount list keeps beside the byte floor of each drive.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FreeShare {
    /// A configured percentage counts as it stands.
    Set(u8),
    /// The default percentage asks for no more than a start does.
    Unset(u8),
}

impl FreeShare {
    /// The percentage this share names.
    pub(crate) fn percent(self) -> u8 {
        match self {
            Self::Set(percent) | Self::Unset(percent) => percent,
        }
    }

    /// The free bytes admission keeps on `space`, whose place in the list has the floor `floor`.
    pub(crate) fn required_free(self, space: DiskSpace, floor: u64) -> u64 {
        match self {
            Self::Set(percent) => space.required_free(floor, percent),
            Self::Unset(percent) => floor.max(start_demand(space.total, 0, percent)),
        }
    }

    /// Whether admission takes this drive.
    pub(crate) fn admits(self, space: DiskSpace, floor: u64) -> bool {
        space.total > 0 && space.free >= self.required_free(space, floor)
    }

    /// The part of a refusal that says how full a drive is, and what was asked where the
    /// demand is a byte count rather than the share itself.
    pub(crate) fn shortage(self, space: DiskSpace, floor: u64) -> String {
        match self {
            Self::Unset(_) if space.total >= SMALL_DRIVE_BYTES => {
                gigabytes(space.free, self.required_free(space, floor))
            }
            _ => format!("{} of {} bytes free", space.free, space.total),
        }
    }
}

/// Free and asked sizes in whole GB, the free size rounded down and the demand up.
pub(crate) fn gigabytes(free: u64, asked: u64) -> String {
    const GB: u64 = 1_000_000_000;
    format!("{} GB free, {} GB asked", free / GB, asked.div_ceil(GB))
}
