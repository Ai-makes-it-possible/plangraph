//! The work disk. A mounted file system that the release build target accepts is used as it
//! is; where nothing is, this installer's own ext4 image is made. No device is formatted.
use super::host::look;
use super::image::{self, IMAGE, RECORD};
use super::mounts::{self, TABLE};
use super::{Applied, Ctx, Entry, State};
use crate::fstab;

pub(super) const WORKDISK: Entry = Entry {
    id: "workdisk",
    root: true,
    needs: &[],
    undo: "umount the work root and remove its fstab row; the image and the data stay",
    check,
    apply,
};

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

/// Sort the work root into its cases. The inner `Err` is a state that ends the step.
fn classify(ctx: &mut Ctx) -> Result<Result<Root, State>, String> {
    let refused = |reason: String| Ok(Err(State::Refused(reason)));
    let row = match mounts::row(ctx)? {
        Ok(row) => row,
        Err(reason) => return refused(reason),
    };
    let ours = row.as_deref() == Some(IMAGE);
    let root = ctx.values.work_root().to_string();
    let named = ctx.values.work_root.is_some();
    if let Some(source) = mounts::mounted(ctx, "SOURCE")? {
        let image = mounts::is_image(ctx, &source)?;
        if let Some(row) = &row {
            let same = if image {
                ours
            } else {
                !ours && mounts::same_source(ctx, &source)?
            };
            if !same {
                return refused(format!(
                    "{root}: {} is mounted and the fstab row names {}",
                    mounts::shown(&source),
                    mounts::shown(row)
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
    match mounts::occupied(ctx, &root)? {
        Some(reason) => refused(reason),
        None => Ok(Ok(Root::Unmounted { row: ours })),
    }
}

/// The mounted image must be the file system that was recorded.
fn verify_mounted(ctx: &mut Ctx) -> Result<Option<State>, String> {
    let recorded = image::recorded(ctx)?.unwrap_or_default();
    let uuid = mounts::mounted(ctx, "UUID")?.unwrap_or_default();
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

/// What a use of the root asks for, before any folder is looked at: the check of the release
/// build target, for the fleet user, and for a file system not ours the free space.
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
    if let Some(reason) = mounts::release_check(ctx, &path)? {
        return Ok(Some(State::Refused(format!("{path}: {reason}"))));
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
        if image::there(ctx)? && image::recorded(ctx)?.is_none() {
            let reason = format!("{RECORD} is absent; the image is not mounted");
            return Ok(State::Refused(reason));
        }
        return Ok(mounts::lacks_discard(ctx)?.map_or(State::Missing, State::Stale));
    }
    if let Some(state) = usable(ctx, &root)? {
        return Ok(state);
    }
    if let Some(lack) = mounts::lacks_discard(ctx)? {
        return Ok(State::Stale(lack));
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
    mounts::give_discard(ctx)?;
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
    let line = format!("{IMAGE} {root} ext4 loop,nofail,discard 0 2");
    // A table that cannot be judged counts as taken; the read below then says why.
    let taken = |table: &str| {
        fstab::rows(table).map_or(true, |rows| {
            rows.iter().any(|r| r.target == target || r.source == IMAGE)
        })
    };
    let added = fstab::append(&ctx.path(TABLE), &line, taken);
    let added = added.map_err(|e| format!("write {TABLE}: {e}"))?;
    if !added && mounts::row(ctx)??.as_deref() != Some(IMAGE) {
        return Err("the mount table changed; run again".into());
    }
    Ok(())
}

fn mount_image(ctx: &mut Ctx, has_row: bool) -> Result<(), String> {
    let root = ctx.values.work_root().to_string();
    let target = fstab::clean(&root);
    if mounts::rows(ctx)??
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
    mounts::give_discard(ctx)?;
    // Looked at again here: making the image takes long.
    if let Some(reason) = mounts::occupied(ctx, &root)? {
        return Err(reason);
    }
    ctx.change(&["mount", &root], &[])
}
