//! The work disk. A mounted file system that the release build target accepts is used as it
//! is; where nothing is, this installer's own ext4 image is made. No device is formatted.
use super::host::look;
use super::image::{self, IMAGE, RECORD};
use super::{Applied, Ctx, Entry, Host, State};
use crate::fstab;
use pg_worker_core::cargo_build_target::{verify, MountProbe};
use std::path::{Path, PathBuf};

pub(super) const WORKDISK: Entry = Entry {
    id: "workdisk",
    root: true,
    needs: &[],
    undo: "umount the work root and remove its fstab row; the image and the data stay",
    check,
    apply,
};

const TABLE: &str = "/etc/fstab";
/// The folders below the work root, as `references/linux.md` L4 makes them.
const FOLDERS: [&str; 5] = [
    "plangraph",
    "plangraph/worktrees",
    "plangraph/cache",
    "plangraph/cargo-target",
    "plangraph/sccache",
];
/// The free space the host profile of `references/linux.md` L8 asks of a work drive.
const MIN_FREE_BYTES: u64 = 20 << 30;

/// What is at the work root.
enum Root {
    /// A file system used as it is, or a named folder that has yet to prove it is one.
    Used,
    /// This installer's image, mounted; `row` says whether `fstab` names it.
    Image { row: bool },
    /// The place of this installer's image, which is not mounted yet.
    Unmounted { row: bool },
}

/// What the release build target reads about mounts, answered by the host.
struct Probe<'a>(&'a dyn Host);

impl MountProbe for Probe<'_> {
    fn mount_points(&self) -> std::io::Result<Vec<PathBuf>> {
        self.0.mount_points()
    }
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
        self.0.identity(path)
    }
    /// Not asked: the fleet user's write access is asked as that user.
    fn writable(&self, _: &Path, _: bool) -> bool {
        false
    }
}

/// The `fstab` rows; the inner `Err` is a table the installer cannot judge.
fn rows(ctx: &Ctx) -> Result<Result<Vec<fstab::Row>, String>, String> {
    let table = fstab::read(&ctx.path(TABLE)).map_err(|e| format!("{TABLE}: {}", e.kind()))?;
    Ok(fstab::rows(&table))
}

/// The `fstab` source of the work root; two rows leave the mounted one open.
fn row(ctx: &Ctx) -> Result<Result<Option<String>, String>, String> {
    let target = fstab::clean(ctx.values.work_root());
    Ok(rows(ctx)?.and_then(|rows| {
        let mut found = rows.into_iter().filter(|r| r.target == target);
        let row = found.next().map(|r| r.source);
        match found.next() {
            Some(_) => Err("two fstab rows name the work root".into()),
            None => Ok(row),
        }
    }))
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

/// Whether the mounted source is the one the row names, both resolved to a device.
fn is_source(ctx: &mut Ctx, source: &str) -> Result<bool, String> {
    let root = ctx.values.work_root().to_string();
    let named = ctx.answer(&[
        "findmnt",
        "--fstab",
        "--evaluate",
        "-n",
        "-o",
        "SOURCE",
        "--mountpoint",
        &root,
    ])?;
    let named = named.ok_or("findmnt cannot read the fstab row")?;
    let resolved = |source: &str| {
        let path = ctx.path(source);
        std::fs::canonicalize(&path).unwrap_or(path)
    };
    Ok(resolved(&named) == resolved(source))
}

/// Why an unmounted work root must not be mounted over.
fn occupied(ctx: &Ctx, root: &str) -> Result<Option<String>, String> {
    let path = ctx.path(root);
    match look(&path, root)? {
        None => Ok(None),
        Some(found) if !found.is_dir() => Ok(Some(format!("{root} is not a folder"))),
        Some(_) => match std::fs::read_dir(&path).and_then(|mut all| all.next().transpose()) {
            Ok(None) => Ok(None),
            Ok(Some(_)) => Ok(Some(format!(
                "{root} holds files; nothing is mounted over them"
            ))),
            Err(e) => Err(format!("{root}: {}", e.kind())),
        },
    }
}

/// Sort the work root into its cases. The inner `Err` is a state that ends the step.
fn classify(ctx: &mut Ctx) -> Result<Result<Root, State>, String> {
    let refused = |reason: String| Ok(Err(State::Refused(reason)));
    let row = match row(ctx)? {
        Ok(row) => row,
        Err(reason) => return refused(reason),
    };
    let ours = row.as_deref() == Some(IMAGE);
    let root = ctx.values.work_root().to_string();
    let named = ctx.values.work_root.is_some();
    if let Some(source) = mounted(ctx, "SOURCE")? {
        let image = is_image(ctx, &source)?;
        if let Some(row) = &row {
            let same = if image {
                ours
            } else {
                !ours && is_source(ctx, &source)?
            };
            if !same {
                return refused(format!(
                    "{root}: {source} is mounted and the fstab row names {row}"
                ));
            }
        }
        if !image {
            return Ok(Ok(Root::Used));
        }
        // An image without our record is somebody's own: used as it is, and only when named.
        return match image::recorded(ctx)? {
            Some(_) => Ok(Ok(Root::Image { row: ours })),
            None if named => Ok(Ok(Root::Used)),
            None => refused(format!(
                "{root} holds an image without the installer's UUID record; give \
                 --work-root {root} to use it as it is"
            )),
        };
    }
    if row.is_some() && !ours {
        return Ok(Err(State::Wait(
            "fstab mounts the work root from another source; mount it first".into(),
        )));
    }
    if row.is_none() && named && look(&ctx.path(&root), &root)?.is_some() {
        return Ok(Ok(Root::Used));
    }
    match occupied(ctx, &root)? {
        Some(reason) => refused(reason),
        None => Ok(Ok(Root::Unmounted { row: ours })),
    }
}

/// The mounted image must be the file system that was recorded.
fn verify_mounted(ctx: &mut Ctx) -> Result<Option<State>, String> {
    let recorded = image::recorded(ctx)?.unwrap_or_default();
    let uuid = mounted(ctx, "UUID")?.unwrap_or_default();
    Ok(if !uuid.is_empty() && uuid == recorded {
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
        let reason = match look(&ctx.path(&path), &path)? {
            None => {
                missing.push(path);
                continue;
            }
            Some(found) if !found.is_dir() => format!("{path} is not a folder"),
            Some(_) => {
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

/// What a use of the root asks for, before any folder is looked at: the rule of the release
/// build target, the fleet user's write access and, for a file system not ours, free space.
fn usable(ctx: &mut Ctx, root: &Root) -> Result<Option<State>, String> {
    if let Root::Unmounted { .. } = root {
        return Ok(None);
    }
    if let Root::Image { .. } = root {
        if let Some(state) = verify_mounted(ctx)? {
            return Ok(Some(state));
        }
    }
    let path = ctx.values.work_root().to_string();
    let probe = Probe(&*ctx.host);
    let points = probe.mount_points();
    if let Err(reason) = verify(&ctx.path(&path), &points, &probe, false) {
        return Ok(Some(State::Refused(format!("{path}: {reason}"))));
    }
    if let Some(state) = writable(ctx)? {
        return Ok(Some(state));
    }
    if let Root::Used = root {
        let (_, free) = image::space(ctx, &path)?;
        if free < MIN_FREE_BYTES {
            return Ok(Some(State::Refused(format!(
                "{path} has {} GB free, {} are needed",
                free >> 30,
                MIN_FREE_BYTES >> 30
            ))));
        }
    }
    Ok(None)
}

fn check(ctx: &mut Ctx) -> Result<State, String> {
    let root = match classify(ctx)? {
        Ok(root) => root,
        Err(state) => return Ok(state),
    };
    if let Root::Unmounted { .. } = root {
        return Ok(if image::there(ctx)? && image::recorded(ctx)?.is_none() {
            State::Refused(format!("{RECORD} is absent; the image is not mounted"))
        } else {
            State::Missing
        });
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
    // A table that cannot be judged counts as taken; the read below then says why.
    let taken = |table: &str| {
        fstab::rows(table).map_or(true, |rows| {
            rows.iter().any(|r| r.target == target || r.source == IMAGE)
        })
    };
    let added = fstab::append(&ctx.path(TABLE), &line, taken);
    if !added.map_err(|e| format!("write {TABLE}: {e}"))? && row(ctx)??.as_deref() != Some(IMAGE) {
        return Err("the mount table changed; run again".into());
    }
    Ok(())
}

fn mount_image(ctx: &mut Ctx, has_row: bool) -> Result<(), String> {
    let root = ctx.values.work_root().to_string();
    let target = fstab::clean(&root);
    if rows(ctx)??
        .iter()
        .any(|r| r.source == IMAGE && r.target != target)
    {
        return Err("fstab already mounts the image elsewhere".into());
    }
    let there = |found: bool| if found { "there" } else { "absent" };
    let image_there = image::there(ctx)?;
    ctx.undo(
        "workdisk",
        &format!("image {}, fstab row {}", there(image_there), there(has_row)),
    )?;
    if image_there {
        image::verify(ctx)?;
    } else {
        image::make(ctx)?;
    }
    if !has_row {
        add_row(ctx)?;
    }
    std::fs::create_dir_all(ctx.path(&root)).map_err(|e| format!("mkdir {root}: {e}"))?;
    ctx.change(&["mount", &root], &[])
}
