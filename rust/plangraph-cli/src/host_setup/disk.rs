//! The work disk: an ext4 image of this installer, or a named device. Nothing that holds a
//! file system is formatted without the owner's typed phrase.
use super::system::{add_row, row, rows};
use super::{host, site, Applied, Ctx, Entry, State};
use crate::atomic;
use std::path::Path;

pub(super) const WORKDISK: Entry = Entry {
    id: "workdisk",
    root: true,
    needs: &[],
    undo: "umount the work root and remove its fstab row; the image and the data stay",
    check,
    apply,
};

const IMAGE: &str = "/var/lib/plangraph-work.img";
/// The folders below the work root, as `references/linux.md` L4 makes them.
const FOLDERS: [&str; 5] = [
    "plangraph",
    "plangraph/worktrees",
    "plangraph/cache",
    "plangraph/cargo-target",
    "plangraph/sccache",
];
const MIN_GB: u64 = 40;

/// The source of what is mounted on the work root now.
fn mounted(ctx: &mut Ctx) -> Result<Option<String>, String> {
    let root = ctx.values.work_root().to_string();
    let output = ctx.capture(&[
        "findmnt",
        "-n",
        "-o",
        "SOURCE",
        "--mountpoint",
        root.as_str(),
    ])?;
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .map(|l| l.trim().to_string())),
        Some(1) => Ok(None),
        _ => Err("findmnt failed".into()),
    }
}

/// A mount with its own device number, not a folder or a bind mount.
fn own_device(ctx: &mut Ctx) -> Result<bool, String> {
    let root = ctx.values.work_root().to_string();
    let parent = Path::new(&root).parent().unwrap_or(Path::new("/"));
    let parent = parent.to_string_lossy().into_owned();
    let numbers = ctx
        .answer(&["stat", "-c", "%d", &root, &parent])?
        .ok_or("stat failed")?;
    let mut numbers = numbers.lines();
    Ok(matches!((numbers.next(), numbers.next()), (Some(a), Some(b)) if a != b))
}

/// Whether what is mounted is what the row names.
fn is_named(ctx: &mut Ctx, row: &str, source: &str) -> Result<bool, String> {
    let root = ctx.values.work_root().to_string();
    for tag in ["UUID", "LABEL", "PARTUUID"] {
        if let Some(value) = row.strip_prefix(tag).and_then(|r| r.strip_prefix('=')) {
            let have = ctx.answer(&["findmnt", "-n", "-o", tag, "--mountpoint", &root])?;
            let have = have.filter(|h| !h.is_empty());
            let have = have.ok_or("the mounted file system has no readable name")?;
            return Ok(have.lines().last() == Some(value));
        }
    }
    if row.starts_with("/dev/") {
        let real = |p: &str| std::fs::canonicalize(ctx.path(p)).unwrap_or_else(|_| p.into());
        return Ok(real(row) == real(source));
    }
    if row.starts_with('/') {
        if !source.starts_with("/dev/loop") {
            return Ok(false);
        }
        let backing = ctx.answer(&["losetup", "-n", "-O", "BACK-FILE", source])?;
        return Ok(backing.ok_or("losetup failed")? == row);
    }
    Ok(row == source)
}

/// The source this run or an earlier one chose; `None` in the second field for a named
/// device that carries no file system yet.
fn chosen(ctx: &mut Ctx) -> Result<(bool, Option<String>), String> {
    let Some(device) = ctx.given_device.clone() else {
        let saved = ctx.values.work_device.clone();
        return Ok((saved.is_some(), saved));
    };
    if device.starts_with("UUID=") {
        return Ok((true, Some(device)));
    }
    let uuid = ctx
        .answer(&["lsblk", "-n", "-d", "-o", "UUID", &device])?
        .ok_or("the named device cannot be read")?;
    Ok((true, (!uuid.is_empty()).then(|| format!("UUID={uuid}"))))
}

/// An adopted row's device source is saved; a kernel device name and a file path are not.
fn learn(ctx: &mut Ctx, source: &str) {
    let stable = ["UUID=", "LABEL=", "PARTUUID=", "/dev/disk/"];
    // A source the saved file would refuse stays in fstab alone.
    if stable.iter().any(|prefix| source.starts_with(prefix)) && site::device_name(source) {
        ctx.values.work_device = Some(source.into());
    }
}

fn prepared(ctx: &mut Ctx) -> Result<bool, String> {
    let user = ctx.user()?;
    let root = ctx.values.work_root().to_string();
    let mut argv = vec![
        "stat".to_string(),
        "-c".into(),
        "%u:%F".into(),
        root.clone(),
    ];
    argv.extend(FOLDERS.iter().map(|folder| format!("{root}/{folder}")));
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let wanted = format!("{}:directory", user.uid);
    Ok(ctx
        .answer(&argv)?
        .is_some_and(|found| found.lines().all(|line| line == wanted)))
}

fn check(ctx: &mut Ctx) -> Result<State, String> {
    let row = row(ctx)?;
    let (named, wanted) = chosen(ctx)?;
    let source = mounted(ctx)?;
    if let Some(row) = &row {
        if named && wanted.as_ref() != Some(row) {
            return Ok(State::Refused("the fstab row names another source".into()));
        }
    }
    let Some(source) = source else {
        return Ok(State::Missing);
    };
    if !own_device(ctx)? {
        return Ok(State::Wait(
            "the work root is not its own file system".into(),
        ));
    }
    let Some(row) = row else {
        // The guide's disk file is mounted by its own task and has no row.
        return Ok(
            if !named && ctx.values.work_root().starts_with("/mnt/wsl/") {
                State::Done
            } else {
                State::Wait("the work root is mounted without an fstab row".into())
            },
        );
    };
    if !is_named(ctx, &row, &source)? {
        return Ok(State::Wait("another disk or image is mounted".into()));
    }
    learn(ctx, &row);
    Ok(if prepared(ctx)? {
        State::Done
    } else {
        State::Missing
    })
}

fn apply(ctx: &mut Ctx) -> Result<Applied, String> {
    if mounted(ctx)?.is_some() {
        own(ctx)?;
        return Ok(Applied::Changed("owner and folders set".into()));
    }
    let root = ctx.values.work_root().to_string();
    let row = row(ctx)?;
    let source = if let Some(device) = ctx.given_device.clone() {
        match device_source(ctx, &device)? {
            Ok(source) => {
                // Later checks use this answer instead of reading the device again.
                ctx.given_device = Some(source.clone());
                source
            }
            Err(reason) => return Ok(Applied::Waiting(reason)),
        }
    } else if let Some(saved) = ctx.values.work_device.clone() {
        if !present(ctx, &saved)? {
            return Ok(Applied::Waiting(
                "the saved work device is not there".into(),
            ));
        }
        saved
    } else {
        row.clone().unwrap_or_else(|| IMAGE.into())
    };
    if rows(ctx)?
        .iter()
        .any(|r| r.source == source && r.target != root)
    {
        return Err("fstab already mounts this source elsewhere".into());
    }
    if source == IMAGE {
        image(ctx)?;
    }
    if row.is_none() {
        let loops = if source == IMAGE { "loop," } else { "" };
        add_row(ctx, &source, &format!("{loops}nofail"))?;
    }
    learn(ctx, &source);
    host::make_dir(&ctx.path(&root)).map_err(|e| format!("mkdir {root}: {e}"))?;
    ctx.change(&["mount", &root], &[])?;
    let found = mounted(ctx)?.ok_or("the work root is not mounted")?;
    if !own_device(ctx)? || !is_named(ctx, &source, &found)? {
        return Err("another file system was mounted; nothing else was changed".into());
    }
    own(ctx)?;
    let before = if row.is_none() {
        "added the fstab row"
    } else {
        "kept the fstab row"
    };
    Ok(Applied::Changed(format!("mounted; {before}")))
}

/// Hand the mounted disk to the fleet user; folders inside it are made as that user.
fn own(ctx: &mut Ctx) -> Result<(), String> {
    let user = ctx.user()?;
    let root = ctx.values.work_root().to_string();
    ctx.change(&["chown", "-h", &format!("{}:", user.name), &root], &[])?;
    let folders: Vec<String> = FOLDERS.iter().map(|f| format!("{root}/{f}")).collect();
    let mut argv = vec!["mkdir", "-p", "--"];
    argv.extend(folders.iter().map(String::as_str));
    ctx.user_change(&argv)
}

fn present(ctx: &mut Ctx, source: &str) -> Result<bool, String> {
    Ok(match source.strip_prefix("UUID=") {
        Some(uuid) => ctx.answer(&["blkid", "-U", uuid])?.is_some(),
        None => true,
    })
}

/// The stable source of the device the owner named, formatting it only on the typed phrase.
/// The inner `Err` is a wait.
fn device_source(ctx: &mut Ctx, device: &str) -> Result<Result<String, String>, String> {
    if device.starts_with("UUID=") {
        return Ok(match present(ctx, device)? {
            true => Ok(device.into()),
            false => Err("the named work device is not there".into()),
        });
    }
    if !device.starts_with("/dev/") {
        return Err("--work-device names no device".into());
    }
    let listed = ctx
        .answer(&["lsblk", "-n", "-P", "-o", "NAME,MOUNTPOINT", device])?
        .ok_or("the named device cannot be read")?;
    let mounts: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.split_once("MOUNTPOINT=\"")?.1.strip_suffix('"'))
        .collect();
    if mounts.contains(&"/") {
        return Err(format!("{device} holds the root file system"));
    }
    if mounts.iter().any(|m| !m.is_empty()) {
        return Err(format!("{device} is mounted"));
    }
    if mounts.len() != 1 {
        return Err(format!("{device} holds partitions or volumes"));
    }
    let probe = ctx.capture(&["blkid", "-p", "-o", "export", device])?;
    if !matches!(probe.status.code(), Some(0 | 2)) {
        return Err(format!("{device} cannot be probed"));
    }
    let probe = String::from_utf8_lossy(&probe.stdout).into_owned();
    let value = |key: &str| {
        probe
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
    };
    let root = ctx.values.work_root();
    let known = value("UUID").map(|uuid| format!("UUID={uuid}"));
    if rows(ctx)?
        .iter()
        .any(|r| r.target != root && (r.source == device || known.as_ref() == Some(&r.source)))
    {
        return Err(format!("fstab already mounts {device} elsewhere"));
    }
    let uuid = if value("TYPE") == Some("ext4") {
        value("UUID").unwrap_or_default().to_string()
    } else {
        if value("PTTYPE").is_some() {
            return Err(format!("{device} has a partition table"));
        }
        format_on_phrase(ctx, device, value("TYPE").unwrap_or("no file system"))?;
        read_uuid(ctx, device)?
    };
    if uuid.is_empty() {
        return Err(format!("no UUID read from {device}"));
    }
    let source = format!("UUID={uuid}");
    ctx.values.work_device = Some(source.clone());
    ctx.save()?;
    Ok(Ok(source))
}

fn format_on_phrase(ctx: &mut Ctx, device: &str, holds: &str) -> Result<(), String> {
    let phrase = format!("yes format {device}");
    let _ = writeln!(
        ctx.out,
        "{device} holds {holds}; formatting erases it. Type \"{phrase}\" to continue:"
    );
    let _ = ctx.out.flush();
    match ctx.host.read_line() {
        None => Err("a format needs a terminal for the typed yes".into()),
        Some(typed) if typed != phrase => Err("the format was not confirmed".into()),
        Some(_) => {
            ctx.change(&["mkfs.ext4", "-q", "-F", device], &[])?;
            // Let udev see the new file system before the mount is checked by its name.
            let _ = ctx.change(&["udevadm", "settle"], &[]);
            Ok(())
        }
    }
}

/// One read; empty when the file system gave none.
fn read_uuid(ctx: &mut Ctx, path: &str) -> Result<String, String> {
    Ok(ctx
        .answer(&["blkid", "-p", "-s", "UUID", "-o", "value", path])?
        .unwrap_or_default())
}

/// Keep the image that is there, or make one under a temporary name and publish it whole.
fn image(ctx: &mut Ctx) -> Result<(), String> {
    let path = ctx.path(IMAGE);
    let record = ctx.path(&format!("{IMAGE}.uuid"));
    if std::fs::symlink_metadata(&path).is_ok() {
        let stat = ctx.answer(&["stat", "-c", "%F:%u:%a", IMAGE])?;
        if stat.as_deref() != Some("regular file:0:600") {
            return Err("foreign image: not a root-owned 0600 file, nothing written".into());
        }
        let kind = ctx.answer(&["blkid", "-p", "-s", "TYPE", "-o", "value", IMAGE])?;
        if kind.as_deref() != Some("ext4") {
            return Err("foreign image: not ext4, nothing written".into());
        }
        if let Ok(recorded) = std::fs::read_to_string(record) {
            if read_uuid(ctx, IMAGE)? != recorded.trim() {
                return Err("the image is not the recorded file system".into());
            }
        }
        return Ok(());
    }
    let gb = match ctx.image_gb {
        Some(gb) => gb,
        None => free_gb(ctx)?,
    };
    if gb < MIN_GB {
        return Err(format!("only {gb} GB usable, {MIN_GB} needed"));
    }
    let new = format!("{IMAGE}.new");
    let staged = ctx.path(&new);
    let size = || -> std::io::Result<()> {
        match std::fs::remove_file(&staged) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        atomic::private_options().open(&staged)?.set_len(gb << 30)
    };
    size().map_err(|e| format!("create {new}: {e}"))?;
    let format = ctx
        .change(&["mkfs.ext4", "-q", "-F", &new], &[])
        .and_then(|()| read_uuid(ctx, &new));
    let uuid = match format {
        Ok(uuid) if !uuid.is_empty() => uuid,
        failed => {
            let _ = std::fs::remove_file(&staged);
            return Err(failed.err().unwrap_or("no UUID read from the image".into()));
        }
    };
    ctx.publish(&format!("{IMAGE}.uuid"), &format!("{uuid}\n"), 0o644)?;
    // A link never replaces a file that appeared meanwhile.
    std::fs::hard_link(&staged, &path)
        .and_then(|()| std::fs::remove_file(&staged))
        .map_err(|e| format!("publish {IMAGE}: {e}"))
}

/// Free space that leaves 20 percent of the disk. Under WSL the image counts against C:.
fn free_gb(ctx: &mut Ctx) -> Result<u64, String> {
    let disk = if ctx.wsl { "/mnt/c" } else { "/var/lib" };
    let text = ctx
        .answer(&["df", "-B1G", "--output=size,avail", disk])?
        .ok_or("df failed")?;
    let numbers: Vec<u64> = text
        .lines()
        .nth(1)
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    let [size, free] = numbers[..] else {
        return Err("df gave no sizes".into());
    };
    Ok(free.saturating_sub(size / 5 + 1))
}
