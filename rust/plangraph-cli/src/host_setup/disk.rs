//! The work disk. A mounted file system, or a folder the caller named, is used as it is;
//! where nothing is, this installer's own ext4 image is made. No device is ever formatted.
use super::host::look;
use super::{Applied, Ctx, Entry, State};
use crate::{atomic, fstab};

pub(super) const WORKDISK: Entry = Entry {
    id: "workdisk",
    root: true,
    needs: &[],
    undo: "umount the work root and remove its fstab row; the image and the data stay",
    check,
    apply,
};

const IMAGE: &str = "/var/lib/plangraph-work.img";
/// The UUID of the file system this installer made in the image.
const RECORD: &str = "/var/lib/plangraph-work.img.uuid";
const TABLE: &str = "/etc/fstab";
/// The folders below the work root, as `references/linux.md` L4 makes them.
const FOLDERS: [&str; 5] = [
    "plangraph",
    "plangraph/worktrees",
    "plangraph/cache",
    "plangraph/cargo-target",
    "plangraph/sccache",
];
const MIN_IMAGE_GB: u64 = 40;
/// The free space the host profile of `references/linux.md` L8 asks of a work drive.
const MIN_FREE_GB: u64 = 20;

/// What is at the work root.
enum Root {
    /// A mounted file system, or a folder the caller named.
    Used,
    /// This installer's image, mounted; `row` says whether `fstab` names it.
    Image { row: bool },
    /// The place of this installer's image, which is not mounted yet.
    Unmounted { row: bool },
}

/// The `fstab` source of the work root; two rows leave the mounted one open.
fn row(ctx: &Ctx) -> Result<Option<String>, String> {
    let table = fstab::read(&ctx.path(TABLE)).map_err(|e| format!("{TABLE}: {}", e.kind()))?;
    let target = fstab::clean(ctx.values.work_root());
    let mut found = fstab::rows(&table)
        .into_iter()
        .filter(|r| r.target == target);
    let row = found.next().map(|r| r.source);
    match found.next() {
        Some(_) => Err("two fstab rows name the work root".into()),
        None => Ok(row),
    }
}

/// One column of what is mounted on the work root now.
fn mounted(ctx: &mut Ctx, column: &str) -> Result<Option<String>, String> {
    let root = ctx.values.work_root().to_string();
    let output = ctx.capture(&["findmnt", "-n", "-o", column, "--mountpoint", &root])?;
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .map(|l| l.trim().to_string())),
        Some(1) => Ok(None),
        _ => Err("findmnt failed".into()),
    }
}

/// Whether a mount source is the loop device of the whole image.
fn is_image(ctx: &mut Ctx, source: &str) -> Result<bool, String> {
    if !source.starts_with("/dev/loop") || source.contains('[') {
        return Ok(false);
    }
    let backing = ctx.answer(&["losetup", "-n", "-O", "BACK-FILE", source])?;
    Ok(backing.ok_or("losetup failed")? == IMAGE)
}

/// Sort the work root into its cases. The inner `Err` is a state that ends the step.
fn classify(ctx: &mut Ctx) -> Result<Result<Root, State>, String> {
    let row = row(ctx)?;
    let ours = row.as_deref() == Some(IMAGE);
    let root = ctx.values.work_root().to_string();
    let refused = |reason: String| Ok(Err(State::Refused(reason)));
    let wait = |reason: &str| Ok(Err(State::Wait(reason.into())));
    if let Some(source) = mounted(ctx, "SOURCE")? {
        return if is_image(ctx, &source)? {
            if row.is_some() && !ours {
                return refused("the fstab row of the work root names another source".into());
            }
            Ok(Ok(Root::Image { row: ours }))
        } else if ours {
            wait("another file system is mounted where fstab puts the image")
        } else {
            Ok(Ok(Root::Used))
        };
    }
    if row.is_some() {
        return if ours {
            Ok(Ok(Root::Unmounted { row: true }))
        } else {
            wait("fstab mounts the work root from another source; mount it first")
        };
    }
    match look(&ctx.path(&root), &root) {
        Err(reason) => refused(reason),
        Ok(None) => Ok(Ok(Root::Unmounted { row: false })),
        Ok(Some(found)) if !found.is_dir() => refused(format!("{root} is not a folder")),
        Ok(Some(_)) if ctx.values.work_root.is_some() => Ok(Ok(Root::Used)),
        Ok(Some(_)) => match std::fs::read_dir(ctx.path(&root)).map(|mut all| all.next()) {
            Ok(None) => Ok(Ok(Root::Unmounted { row: false })),
            Ok(Some(_)) => refused(format!(
                "{root} holds files; name it with --work-root to use it as it is"
            )),
            Err(e) => refused(format!("{root}: {}", e.kind())),
        },
    }
}

/// The recorded UUID; an image without a readable record cannot be told from any other.
fn recorded(ctx: &Ctx) -> Result<String, String> {
    match std::fs::read_to_string(ctx.path(RECORD)) {
        Ok(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
        Ok(_) => Err(format!("{RECORD} is empty")),
        Err(e) => Err(format!("{RECORD}: {}", e.kind())),
    }
}

/// The mounted image must be the file system that was recorded.
fn verify_mounted(ctx: &mut Ctx) -> Result<Option<State>, String> {
    let recorded = match recorded(ctx) {
        Ok(uuid) => uuid,
        Err(reason) => return Ok(Some(State::Refused(reason))),
    };
    let uuid = mounted(ctx, "UUID")?.unwrap_or_default();
    Ok(if uuid == recorded {
        None
    } else if !uuid.is_empty() {
        Some(State::Refused(format!(
            "the mounted image is not the file system in {RECORD}"
        )))
    } else if ctx.host.uid() != 0 {
        Some(State::Wait("root".into()))
    } else {
        Some(State::Refused("the mounted image gives no UUID".into()))
    })
}

/// The `(size, free)` gigabytes of the file system that holds `path`.
fn space(ctx: &mut Ctx, path: &str) -> Result<(u64, u64), String> {
    let text = ctx
        .answer(&["df", "-B1G", "--output=size,avail", path])?
        .ok_or("df failed")?;
    let numbers: Vec<u64> = text
        .lines()
        .nth(1)
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match numbers[..] {
        [size, free] => Ok((size, free)),
        _ => Err("df gave no sizes".into()),
    }
}

fn writable(ctx: &mut Ctx) -> Result<Option<State>, String> {
    let user = ctx.user()?.name;
    let root = ctx.values.work_root().to_string();
    match ctx.user_capture(&["test", "-w", &root])?.status.code() {
        Some(0) => Ok(None),
        Some(1) => Ok(Some(State::Refused(format!(
            "{root} is not writable by {user}"
        )))),
        _ => Err(format!("cannot test {root}")),
    }
}

/// The folders that are missing. One that is not the fleet user's is named and left alone.
fn folders(ctx: &mut Ctx) -> Result<Result<Vec<String>, State>, String> {
    let uid = ctx.user()?.uid.to_string();
    let mut missing = Vec::new();
    for folder in FOLDERS {
        let path = format!("{}/{folder}", ctx.values.work_root());
        let reason = match look(&ctx.path(&path), &path) {
            Err(reason) => reason,
            Ok(None) => {
                missing.push(path);
                continue;
            }
            Ok(Some(found)) if !found.is_dir() => format!("{path} is not a folder"),
            Ok(Some(_)) => {
                let owner = ctx.answer(&["stat", "-c", "%u", &path])?;
                let owner = owner.ok_or_else(|| format!("stat {path} failed"))?;
                if owner == uid {
                    continue;
                }
                format!("{path} belongs to another user (uid {owner})")
            }
        };
        return Ok(Err(State::Refused(reason)));
    }
    Ok(Ok(missing))
}

/// What a use of the root asks for, before any folder is looked at.
fn usable(ctx: &mut Ctx, root: &Root) -> Result<Option<State>, String> {
    match root {
        Root::Unmounted { .. } => Ok(None),
        Root::Image { .. } => match verify_mounted(ctx)? {
            Some(state) => Ok(Some(state)),
            None => writable(ctx),
        },
        Root::Used => {
            if let Some(state) = writable(ctx)? {
                return Ok(Some(state));
            }
            let path = ctx.values.work_root().to_string();
            let (_, free) = space(ctx, &path)?;
            Ok((free < MIN_FREE_GB).then(|| {
                State::Refused(format!(
                    "{path} has {free} GB free, {MIN_FREE_GB} are needed"
                ))
            }))
        }
    }
}

fn check(ctx: &mut Ctx) -> Result<State, String> {
    let root = match classify(ctx)? {
        Ok(root) => root,
        Err(state) => return Ok(state),
    };
    if let Root::Unmounted { .. } = root {
        let image = look(&ctx.path(IMAGE), IMAGE).and_then(|found| match found {
            Some(_) => recorded(ctx).map(drop),
            None => Ok(()),
        });
        return Ok(image.map_or_else(State::Refused, |()| State::Missing));
    }
    if let Some(state) = usable(ctx, &root)? {
        return Ok(state);
    }
    Ok(match folders(ctx)? {
        Err(state) => state,
        Ok(missing) if !missing.is_empty() => State::Missing,
        Ok(_) if matches!(root, Root::Image { row: false }) => State::Missing,
        Ok(_) => State::Done,
    })
}

fn end(state: State) -> Result<Applied, String> {
    match state {
        State::Wait(reason) => Ok(Applied::Waiting(reason)),
        State::Refused(reason) => Err(reason),
        other => Err(format!("the work root changed: {other:?}")),
    }
}

/// Every case is sorted and verified again right before anything is changed in it.
fn apply(ctx: &mut Ctx) -> Result<Applied, String> {
    if let Ok(Root::Unmounted { row }) = classify(ctx)? {
        mount_image(ctx, row)?;
    }
    let root = match classify(ctx)? {
        Ok(Root::Unmounted { .. }) => return Err("the work root is not mounted".into()),
        Ok(root) => root,
        Err(state) => return end(state),
    };
    if let Some(state) = usable(ctx, &root)? {
        return end(state);
    }
    if let Root::Image { row: false } = root {
        ctx.undo("workdisk", "no fstab row for the image")?;
        add_row(ctx)?;
    }
    let missing = match folders(ctx)? {
        Ok(missing) => missing,
        Err(state) => return end(state),
    };
    if !missing.is_empty() {
        ctx.undo("workdisk", &format!("absent: {}", missing.join(" ")))?;
        let mut argv = vec!["mkdir", "-m", "0755", "--"];
        argv.extend(missing.iter().map(String::as_str));
        ctx.user_change(&argv)?;
    }
    Ok(Applied::Changed("work root ready".into()))
}

fn add_row(ctx: &mut Ctx) -> Result<(), String> {
    let root = ctx.values.work_root().to_string();
    let target = fstab::clean(&root);
    let line = format!("{IMAGE} {root} ext4 loop,nofail 0 2");
    let taken = |table: &str| {
        fstab::rows(table)
            .iter()
            .any(|r| r.target == target || r.source == IMAGE)
    };
    let added = fstab::append(&ctx.path(TABLE), &line, taken);
    if !added.map_err(|e| format!("write {TABLE}: {e}"))? && row(ctx)?.as_deref() != Some(IMAGE) {
        return Err("the mount table changed; run again".into());
    }
    Ok(())
}

fn mount_image(ctx: &mut Ctx, has_row: bool) -> Result<(), String> {
    let root = ctx.values.work_root().to_string();
    let table = fstab::read(&ctx.path(TABLE)).map_err(|e| format!("{TABLE}: {}", e.kind()))?;
    let target = fstab::clean(&root);
    if fstab::rows(&table)
        .iter()
        .any(|r| r.source == IMAGE && r.target != target)
    {
        return Err("fstab already mounts the image elsewhere".into());
    }
    let there = |found: bool| if found { "there" } else { "absent" };
    let image_there = look(&ctx.path(IMAGE), IMAGE)?.is_some();
    ctx.undo(
        "workdisk",
        &format!("image {}, fstab row {}", there(image_there), there(has_row)),
    )?;
    if image_there {
        verify_image(ctx)?;
    } else {
        make_image(ctx)?;
    }
    if !has_row {
        add_row(ctx)?;
    }
    std::fs::create_dir_all(ctx.path(&root)).map_err(|e| format!("mkdir {root}: {e}"))?;
    ctx.change(&["mount", &root], &[])
}

/// One read; empty when the file system gave none.
fn read_uuid(ctx: &mut Ctx, path: &str) -> Result<String, String> {
    Ok(ctx
        .answer(&["blkid", "-p", "-s", "UUID", "-o", "value", path])?
        .unwrap_or_default())
}

/// An image that is there is used only as the recorded one, and is never written to.
fn verify_image(ctx: &mut Ctx) -> Result<(), String> {
    let recorded = recorded(ctx)?;
    let stat = ctx.answer(&["stat", "-c", "%F:%u:%a", IMAGE])?;
    if stat.as_deref() != Some("regular file:0:600") {
        return Err("foreign image: not a root-owned 0600 file, nothing written".into());
    }
    let kind = ctx.answer(&["blkid", "-p", "-s", "TYPE", "-o", "value", IMAGE])?;
    if kind.as_deref() != Some("ext4") {
        return Err("foreign image: not ext4, nothing written".into());
    }
    if read_uuid(ctx, IMAGE)? != recorded {
        return Err(format!("the image is not the file system in {RECORD}"));
    }
    Ok(())
}

/// Make the image under a temporary name, owned inside by the fleet user, and publish it whole.
fn make_image(ctx: &mut Ctx) -> Result<(), String> {
    let gb = match ctx.image_gb {
        Some(gb) => gb,
        // Free space that leaves 20 percent. Under WSL the image counts against C:.
        None => {
            let disk = if ctx.wsl { "/mnt/c" } else { "/var/lib" };
            let (size, free) = space(ctx, disk)?;
            free.saturating_sub(size / 5 + 1)
        }
    };
    if gb < MIN_IMAGE_GB {
        return Err(format!("only {gb} GB usable, {MIN_IMAGE_GB} needed"));
    }
    let user = ctx.user()?;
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
    let owner = format!("root_owner={}:{}", user.uid, user.gid);
    let format = ctx
        .change(&["mkfs.ext4", "-q", "-F", "-E", &owner, &new], &[])
        .and_then(|()| read_uuid(ctx, &new));
    let uuid = match format {
        Ok(uuid) if !uuid.is_empty() => uuid,
        failed => {
            let _ = std::fs::remove_file(&staged);
            return Err(failed.err().unwrap_or("no UUID read from the image".into()));
        }
    };
    ctx.publish(RECORD, &format!("{uuid}\n"))?;
    // A link never replaces a file that appeared meanwhile.
    std::fs::hard_link(&staged, ctx.path(IMAGE))
        .and_then(|()| std::fs::remove_file(&staged))
        .map_err(|e| format!("publish {IMAGE}: {e}"))
}
