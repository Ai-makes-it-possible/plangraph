//! A host profile proposed from the drives a computer really has, and the check that a profile
//! still names the roomiest work drive.
use super::{home_form, HostProfile};
use std::io;
use std::path::{Path, PathBuf};

/// What lies under a work mount: on WSL the Windows drive that holds its disk file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// Not WSL: the free space of the mount is the real one.
    Direct,
    /// The Windows drive `letter` holds the disk file and has `free_gb` GiB free.
    Windows { letter: char, free_gb: u64 },
    /// WSL, and the Windows drive is not known: the Linux free space may promise too much.
    Unknown,
}

/// A work mount and its free space in GiB, as the guest sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measured {
    pub path: PathBuf,
    pub free_gb: u64,
    pub backing: Backing,
}

impl Measured {
    /// The space that is really there: the smaller of the guest and the Windows drive behind it.
    pub fn real_gb(&self) -> u64 {
        match self.backing {
            Backing::Windows { free_gb, .. } => free_gb.min(self.free_gb),
            _ => self.free_gb,
        }
    }

    /// One line on how much room the drive has and how sure that is.
    fn note(&self) -> String {
        match self.backing {
            Backing::Direct => format!("{} GiB free when measured.", self.free_gb),
            Backing::Windows { letter, free_gb } => format!(
                "{} GiB free when measured: {} GiB in Linux, {free_gb} GiB on Windows drive {}:.",
                self.real_gb(),
                self.free_gb,
                letter.to_ascii_uppercase()
            ),
            Backing::Unknown => format!(
                "{} GiB free in Linux; the Windows drive behind it is not known, so that is not a promise. Name its disk file in [drives.wsl].",
                self.free_gb
            ),
        }
    }
}

/// The Windows drive letter a WSL work mount is named for: `pgwork-e` and `pgworke` are on E:.
pub fn backing_letter(mount: &Path) -> Option<char> {
    let name = mount.file_name()?.to_str()?;
    let tail = name.strip_prefix("pgwork")?;
    let tail = tail.strip_prefix('-').unwrap_or(tail);
    let mut chars = tail.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_lowercase() => Some(letter),
        _ => None,
    }
}

/// Profile text for `host`: every measured drive, the one with the most free space first.
/// The text is parsed before it is returned, so it is always a valid profile.
pub fn propose(host: &str, measured: &[Measured]) -> Result<String, String> {
    let mut drives = measured.to_vec();
    drives.sort_by(|a, b| b.real_gb().cmp(&a.real_gb()).then(a.path.cmp(&b.path)));
    let mut text = format!(
        "# Proposed from the measured drives; the most free space first.\nhost = \"{host}\"\n"
    );
    for (index, drive) in drives.iter().enumerate() {
        let path = drive.path.to_string_lossy();
        text.push_str(&format!(
            "\n# {}\n[[drives]]\npath = \"{path}\"\nroles = [\"build\", \"worktree\"]\norder = {}\n",
            drive.note(),
            index + 1
        ));
    }
    HostProfile::parse(&text)?;
    Ok(text)
}

/// Create `path` with the profile proposed from this computer's drives. A file that exists is
/// never replaced: the result says whether a file was written.
pub fn write_new(path: &Path, host: &str) -> io::Result<bool> {
    let text = propose(host, &measure_local()).map_err(io::Error::other)?;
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

/// Measured work mounts the profile does not list whose free space is more than twice the free
/// space of the roomiest listed drive. A profile that lists none counts that space as one GiB.
pub fn unlisted_larger(profile: &HostProfile, home: &Path, measured: &[Measured]) -> Vec<Measured> {
    let listed: Vec<PathBuf> = profile
        .drives
        .iter()
        .map(|drive| {
            let path = home_form(&drive.path);
            path.strip_prefix("$HOME/")
                .map_or_else(|| PathBuf::from(&path), |tail| home.join(tail))
        })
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

/// The backing of `mount`: direct off WSL; on WSL the Windows drive its name gives, when that
/// drive's free space can be read through `windows_free`, else unknown.
pub fn backing_of(mount: &Path, wsl: bool, windows_free: impl Fn(char) -> Option<u64>) -> Backing {
    if !wsl {
        return Backing::Direct;
    }
    backing_letter(mount)
        .and_then(|letter| {
            Some(Backing::Windows {
                letter,
                free_gb: windows_free(letter)?,
            })
        })
        .unwrap_or(Backing::Unknown)
}

/// Every writable work mount of this computer with its free space.
#[cfg(target_os = "linux")]
pub fn measure_local() -> Vec<Measured> {
    use crate::cargo_build_target::{verify, BuildMountProbe};
    const DISKS: [&[u8]; 6] = [b"ext4", b"xfs", b"btrfs", b"f2fs", b"ext3", b"ext2"];
    let Ok(table) = std::fs::read("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let points = crate::reap_journal::mount_points();
    let Ok(rows) = crate::proc_mounts::mount_filesystems(&table) else {
        return Vec::new();
    };
    let wsl = crate::wsl::mount_context().0;
    let windows_free = |letter: char| {
        let drive = PathBuf::from(format!("/mnt/{letter}"));
        let mounted = points.as_ref().is_ok_and(|points| points.contains(&drive));
        let space = crate::disk_runtime::disk_space(&drive).ok()?;
        mounted.then_some(space.free >> 30)
    };
    let mut found: Vec<Measured> = Vec::new();
    for row in rows {
        let (mount, kind) = (row.mount.point, row.kind.unwrap_or_default());
        if mount == Path::new("/")
            || !DISKS.contains(&kind)
            || found.iter().any(|seen| seen.path == mount)
            || verify(&mount, &points, &BuildMountProbe, true).is_err()
        {
            continue;
        }
        if let Ok(space) = crate::disk_runtime::disk_space(&mount) {
            found.push(Measured {
                free_gb: space.free >> 30,
                backing: backing_of(&mount, wsl, windows_free),
                path: mount,
            });
        }
    }
    found
}

#[cfg(not(target_os = "linux"))]
pub fn measure_local() -> Vec<Measured> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(path: &str, free_gb: u64) -> Measured {
        Measured {
            path: path.into(),
            free_gb,
            backing: Backing::Direct,
        }
    }

    #[test]
    fn the_proposal_lists_the_roomiest_drive_first_and_is_a_valid_profile() {
        let text = propose("fixture", &[drive("/mnt/a", 100), drive("/mnt/b", 400)]).unwrap();
        let profile = HostProfile::parse(&text).unwrap();
        let order: Vec<_> = profile.drives.iter().map(|d| (&*d.path, d.order)).collect();
        assert_eq!(order, [("/mnt/b", 1), ("/mnt/a", 2)]);
        assert!(text.contains("400 GiB free when measured"));
        assert!(propose("not a host!", &[]).is_err());
    }

    #[test]
    fn an_unlisted_drive_warns_only_above_twice_the_used_one() {
        let profile = HostProfile::parse(
            "host = \"fixture\"\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 1\n",
        )
        .unwrap();
        let home = Path::new("/srv/fixture");
        let measured = [
            drive("/mnt/a", 100),
            drive("/mnt/b", 200),
            drive("/mnt/c", 201),
        ];
        assert_eq!(
            unlisted_larger(&profile, home, &measured),
            [drive("/mnt/c", 201)]
        );
        let none = HostProfile::parse("host = \"fixture\"\n").unwrap();
        assert_eq!(unlisted_larger(&none, home, &measured).len(), 3);
    }

    #[test]
    fn a_windows_drive_with_less_room_caps_the_free_space_of_the_disk_on_it() {
        let table = |letter| match letter {
            'c' => Some(78),
            'e' => Some(300),
            _ => None,
        };
        let on_e = backing_of(Path::new("/mnt/wsl/pgwork-e"), true, table);
        assert_eq!(
            on_e,
            Backing::Windows {
                letter: 'e',
                free_gb: 300
            }
        );
        for name in ["pgworkg", "pgwork"] {
            let mount = Path::new("/mnt/wsl").join(name);
            assert_eq!(backing_of(&mount, true, table), Backing::Unknown);
        }
        let off_wsl = backing_of(Path::new("/mnt/wsl/pgwork-e"), false, table);
        assert_eq!(off_wsl, Backing::Direct);

        let capped = Measured {
            path: "/mnt/wsl/pgwork-e".into(),
            free_gb: 150,
            backing: on_e,
        };
        assert_eq!(capped.real_gb(), 150);
        let tight = Measured {
            backing: Backing::Windows {
                letter: 'c',
                free_gb: 78,
            },
            ..capped
        };
        assert_eq!(tight.real_gb(), 78);
        let unknown = Measured {
            path: "/mnt/wsl/pgworkg".into(),
            free_gb: 746,
            backing: Backing::Unknown,
        };
        let text = propose("fixture", &[unknown, tight]).unwrap();
        assert!(text
            .contains("78 GiB free when measured: 150 GiB in Linux, 78 GiB on Windows drive C:"));
        assert!(text.contains("not known, so that is not a promise"));
        assert!(HostProfile::parse(&text).is_ok());
    }

    #[test]
    fn write_new_creates_a_missing_profile_and_keeps_an_existing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts/fixture.toml");
        assert!(write_new(&path, "fixture").unwrap());
        assert!(HostProfile::load(&path).is_ok());
        std::fs::write(&path, "host = \"fixture\"\n# mine\n").unwrap();
        assert!(!write_new(&path, "fixture").unwrap());
        assert!(std::fs::read_to_string(&path).unwrap().contains("# mine"));
    }
}
