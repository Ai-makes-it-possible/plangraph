//! A host profile proposed from the drives a computer really has, fastest first, and the checks
//! that a profile still names them. The measuring lives in [`super::measure`].
use super::speed::Speed;
use super::{home_form, HostProfile};
use std::io;
use std::path::{Path, PathBuf};

pub use super::measure::{measure_local, measure_speeds, Evidence};

/// What stays really free on a Windows drive behind a WSL disk, whatever the disk reports.
pub const KEEP_REAL_GB: u64 = 40;
/// The floor of a drive nothing is known to limit.
pub const DEFAULT_FLOOR_GB: u64 = 50;

/// What lies under a work mount: on WSL the Windows drive that holds its disk file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// Not WSL: the free space of the mount is the real one.
    Direct,
    /// The Windows drive `letter` holds the disk file and has `free_gb` GiB free.
    Windows { letter: char, free_gb: u64 },
    /// The disk file the profile names and the free space that shrank when the disk was written
    /// to point at different drives; `free_gb` is the smaller free space of the two.
    Contradiction {
        declared: char,
        found: char,
        free_gb: u64,
    },
    /// WSL, and the Windows drive is not known: the Linux free space may promise too much.
    Unknown,
}

/// A work mount, its free space in GiB as the guest sees it, and how fast it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measured {
    pub path: PathBuf,
    pub free_gb: u64,
    pub backing: Backing,
    pub speed: Option<Speed>,
}

impl Measured {
    /// A drive without a measured speed.
    pub fn new(path: impl Into<PathBuf>, free_gb: u64, backing: Backing) -> Self {
        Self {
            path: path.into(),
            free_gb,
            backing,
            speed: None,
        }
    }

    /// The space that is really there: the smaller of the guest and the Windows drive behind it.
    pub fn real_gb(&self) -> u64 {
        match self.backing {
            Backing::Windows { free_gb, .. } | Backing::Contradiction { free_gb, .. } => {
                free_gb.min(self.free_gb)
            }
            _ => self.free_gb,
        }
    }

    /// The floor that keeps [`KEEP_REAL_GB`] really free on the Windows drive: the space inside
    /// the disk minus what the drive has beyond that.
    pub fn floor_gb(&self) -> u64 {
        match self.backing {
            Backing::Windows { free_gb, .. } | Backing::Contradiction { free_gb, .. } => {
                (self.free_gb + KEEP_REAL_GB)
                    .saturating_sub(free_gb)
                    .max(DEFAULT_FLOOR_GB)
            }
            _ => DEFAULT_FLOOR_GB,
        }
    }

    /// The comment of the drive's block: room, the drive behind it, speed.
    fn note(&self) -> String {
        let room = match self.backing {
            Backing::Direct => format!("{} GiB free when measured.", self.free_gb),
            Backing::Windows { letter, free_gb } => format!(
                "{} GiB free when measured: {} GiB in Linux, {free_gb} GiB on Windows drive {}:.",
                self.real_gb(),
                self.free_gb,
                letter.to_ascii_uppercase()
            ),
            Backing::Contradiction {
                declared, found, ..
            } => format!(
                "{} GiB free when measured, but the disk file says drive {}: and the free space says {}:; the smaller counts. Fix [drives.wsl].",
                self.real_gb(),
                declared.to_ascii_uppercase(),
                found.to_ascii_uppercase()
            ),
            Backing::Unknown => format!(
                "{} GiB free in Linux; the Windows drive behind it is not known, so that is not a promise. Name its disk file in [drives.wsl].",
                self.free_gb
            ),
        };
        match self.speed {
            Some(speed) => format!(
                "{room} Speed {} MiB/s write, {} MiB/s read.",
                speed.write_mib_s, speed.read_mib_s
            ),
            None => format!("{room} Speed not measured."),
        }
    }

    /// The home-relative path the profile writes: the system disk is its cache folder.
    fn profile_path(&self, home: &Path) -> String {
        match self.path.strip_prefix(home) {
            Ok(tail) => format!("$HOME/{}", tail.display()),
            Err(_) => self.path.to_string_lossy().into_owned(),
        }
    }

    /// Whether this is the system disk rather than a work mount.
    fn is_system(&self, home: &Path) -> bool {
        self.path.starts_with(home)
    }

    fn block(&self, home: &Path, order: usize) -> String {
        let roles = if self.is_system(home) {
            "\"tmp\", \"cache\""
        } else {
            "\"build\", \"worktree\", \"tmp\", \"cache\""
        };
        format!(
            "\n# {}\n[[drives]]\npath = \"{}\"\nroles = [{roles}]\norder = {order}\nmin_free_gb = {}\n",
            self.note(),
            self.profile_path(home),
            self.floor_gb()
        )
    }
}

/// The drives fastest first; the ones not measured go after, the roomiest first.
fn fastest_first(measured: &[Measured]) -> Vec<&Measured> {
    let mut drives: Vec<&Measured> = measured.iter().collect();
    drives.sort_by(|a, b| {
        let score = |drive: &Measured| drive.speed.map_or(0, Speed::score);
        score(b)
            .cmp(&score(a))
            .then(b.real_gb().cmp(&a.real_gb()))
            .then(a.path.cmp(&b.path))
    });
    drives
}

/// The Windows drive letter a WSL work mount is named for: `pgwork-e` and `pgworke` are on E:.
/// A display hint for Telemetry only: a proposal, a floor and an alarm use evidence, never this.
pub fn backing_letter(mount: &Path) -> Option<char> {
    let tail = mount.file_name()?.to_str()?.strip_prefix("pgwork")?;
    let mut chars = tail.strip_prefix('-').unwrap_or(tail).chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_lowercase() => Some(letter),
        _ => None,
    }
}

/// Profile text for `host`: every measured drive, the fastest first, each with the floor that
/// keeps its real drive from filling, and every role picking its first drive with room.
/// The text is parsed before it is returned, so it is always a valid profile.
pub fn propose(host: &str, home: &Path, measured: &[Measured]) -> Result<String, String> {
    let drives = fastest_first(measured);
    let mut text = format!(
        "# Proposed from the measured drives; the fastest first. A role uses its first drive that\n# has room above min_free_gb, the next one when that is full, and the first again after cleanup.\nhost = \"{host}\"\n"
    );
    let with = |system: bool| drives.iter().any(|drive| drive.is_system(home) == system);
    if !drives.is_empty() {
        text.push_str("\n[selection]\n");
        for (role, any) in [
            ("build", with(false)),
            ("worktree", with(false)),
            ("tmp", true),
            ("cache", true),
        ] {
            if any {
                text.push_str(&format!("{role} = \"ordered\"\n"));
            }
        }
    }
    for (index, drive) in drives.iter().enumerate() {
        text.push_str(&drive.block(home, index + 1));
    }
    HostProfile::parse(&text)?;
    Ok(text)
}

/// Create `path` with the profile proposed from this computer's drives. A file that exists is
/// never replaced: the result says whether a file was written.
pub fn write_new(path: &Path, host: &str, home: &Path, speed: bool) -> io::Result<bool> {
    let mut drives = measure_local(
        home,
        Evidence {
            profile: None,
            probe: speed,
        },
    );
    if speed {
        measure_speeds(&mut drives, &|_| false);
    }
    let text = propose(host, home, &drives).map_err(io::Error::other)?;
    write_proposed(path, &text)
}

/// Create `path` with `text`, unless a file is there: the result says whether it was written.
pub fn write_proposed(path: &Path, text: &str) -> io::Result<bool> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => io::Write::write_all(&mut file, text.as_bytes()).map(|()| true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// The path a listed drive stands for on this computer.
pub fn listed_path(path: &str, home: &Path) -> PathBuf {
    let path = home_form(path);
    path.strip_prefix("$HOME/")
        .map_or_else(|| PathBuf::from(&path), |tail| home.join(tail))
}

/// Lines on how a profile that exists differs from what the measuring would propose: drives it
/// does not list (with the block to add) and a speed order unlike its own. The profile is never
/// touched; these are proposals for its owner.
pub fn differences(profile: &HostProfile, home: &Path, measured: &[Measured]) -> Vec<String> {
    let listed: Vec<PathBuf> = profile
        .drives
        .iter()
        .map(|drive| listed_path(&drive.path, home))
        .collect();
    let mut lines = Vec::new();
    let next = profile.drives.iter().map(|d| d.order).max().unwrap_or(0) as usize;
    for (index, drive) in fastest_first(measured)
        .into_iter()
        .filter(|drive| !listed.contains(&drive.path))
        .enumerate()
    {
        lines.push(format!(
            "unlisted drive {}; to use it add:{}",
            drive.path.display(),
            drive.block(home, next + index + 1)
        ));
    }
    let by_speed: Vec<PathBuf> = fastest_first(measured)
        .into_iter()
        .filter(|drive| listed.contains(&drive.path) && drive.speed.is_some())
        .map(|drive| drive.path.clone())
        .collect();
    let mut by_order: Vec<_> = profile.drives.iter().collect();
    by_order.sort_by_key(|drive| drive.order);
    let in_file: Vec<PathBuf> = by_order
        .iter()
        .map(|drive| listed_path(&drive.path, home))
        .filter(|path| by_speed.contains(path))
        .collect();
    if by_speed != in_file {
        let names = |paths: &[PathBuf]| {
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!(
            "speed order is {} but the file orders {}; change one with `host-profile set`",
            names(&by_speed),
            names(&in_file)
        ));
    }
    lines
}

/// Measured work mounts the profile does not list whose free space is more than twice the free
/// space of the roomiest listed drive. A profile that lists none counts that space as one GiB.
pub fn unlisted_larger(profile: &HostProfile, home: &Path, measured: &[Measured]) -> Vec<Measured> {
    let listed: Vec<PathBuf> = profile
        .drives
        .iter()
        .map(|drive| listed_path(&drive.path, home))
        .collect();
    let used = measured
        .iter()
        .filter(|drive| listed.contains(&drive.path))
        .map(Measured::real_gb)
        .max()
        .unwrap_or(1);
    measured
        .iter()
        .filter(|drive| !listed.contains(&drive.path) && drive.real_gb() > used.saturating_mul(2))
        .cloned()
        .collect()
}

/// The backing of a disk: direct off WSL; on WSL the Windows drive its disk file names
/// (`declared`) or the free space that shrank when it was written to (`found`), when that
/// drive's free space can be read through `windows_free`. Two different answers are a
/// contradiction. A name never counts.
pub fn backing_of(
    wsl: bool,
    declared: Option<char>,
    found: Option<char>,
    windows_free: impl Fn(char) -> Option<u64>,
) -> Backing {
    if !wsl {
        return Backing::Direct;
    }
    match (declared, found) {
        (Some(declared), Some(found)) if declared != found => Backing::Contradiction {
            declared,
            found,
            free_gb: windows_free(declared)
                .unwrap_or(0)
                .min(windows_free(found).unwrap_or(0)),
        },
        (Some(letter), _) | (None, Some(letter)) => {
            windows_free(letter).map_or(Backing::Unknown, |free_gb| Backing::Windows {
                letter,
                free_gb,
            })
        }
        (None, None) => Backing::Unknown,
    }
}

#[cfg(test)]
mod tests;
