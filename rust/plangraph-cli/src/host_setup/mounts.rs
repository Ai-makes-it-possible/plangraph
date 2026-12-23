//! What is mounted on the work root, held against what `fstab` and the image say, and the
//! one rule that makes a work root usable.
use super::host::look;
use super::image::IMAGE;
use super::site::plain_path;
use super::Ctx;
use crate::fstab;
use pg_worker_core::cargo_build_target::{verify, MountProbe};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

pub(super) const TABLE: &str = "/etc/fstab";

/// The `fstab` rows; the inner `Err` is a table the installer cannot judge.
pub(super) fn rows(ctx: &Ctx) -> Result<Result<Vec<fstab::Row>, String>, String> {
    let table = fstab::read(&ctx.path(TABLE)).map_err(|e| format!("{TABLE}: {}", e.kind()))?;
    Ok(fstab::rows(&table))
}

/// The `fstab` source of the work root; two rows leave the mounted one open.
pub(super) fn row(ctx: &Ctx) -> Result<Result<Option<String>, String>, String> {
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
pub(super) fn mounted(ctx: &mut Ctx, column: &str) -> Result<Option<String>, String> {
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

/// The file behind a loop device, as the kernel names it.
fn backing(ctx: &Ctx, device: &str) -> Result<Option<String>, String> {
    let Some(name) = device
        .strip_prefix("/dev/")
        .filter(|name| name.starts_with("loop") && !name.contains(['/', '[']))
    else {
        return Ok(None);
    };
    let file = format!("/sys/block/{name}/loop/backing_file");
    match std::fs::read_to_string(ctx.path(&file)) {
        Ok(text) => Ok(Some(text.trim_end_matches('\n').to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{file}: {}", e.kind())),
    }
}

/// Whether a mount source is the loop device of the whole image.
pub(super) fn is_image(ctx: &Ctx, source: &str) -> Result<bool, String> {
    Ok(backing(ctx, source)?.as_deref() == Some(IMAGE))
}

/// Whether the mounted source is the one the row names. A loop device stands for its backing
/// file too, and Btrfs appends the subvolume in brackets.
pub(super) fn same_source(ctx: &mut Ctx, source: &str) -> Result<bool, String> {
    let root = ctx.values.work_root().to_string();
    let columns = ["findmnt", "--fstab", "--evaluate", "-n", "-o", "SOURCE"];
    let named = ctx.answer(&[&columns[..], &["--mountpoint", &root]].concat())?;
    let named = named.ok_or("findmnt cannot read the fstab row")?;
    let mut source = source.to_string();
    if mounted(ctx, "FSTYPE")?.as_deref() == Some("btrfs") {
        source.truncate(source.find('[').unwrap_or(source.len()));
    }
    let resolved = |source: &str| {
        let path = ctx.path(source);
        std::fs::canonicalize(&path).unwrap_or(path)
    };
    let file = backing(ctx, &source)?;
    let named = resolved(&named);
    Ok(resolved(&source) == named || file.is_some_and(|file| resolved(&file) == named))
}

/// A source is repeated only in a form that cannot carry a login.
pub(super) fn shown(source: &str) -> &str {
    let tagged = ["/dev/", "UUID=", "LABEL=", "PARTUUID="];
    if tagged.iter().any(|t| source.starts_with(t)) || plain_path(source) {
        source
    } else {
        "a source that is not shown"
    }
}

/// The release build target's questions, answered for the fleet user who will build there.
struct Probe<'a, 'c> {
    ctx: RefCell<&'a mut Ctx<'c>>,
    /// Why a question got no answer; the verdict then means nothing.
    failed: RefCell<Option<String>>,
}

impl MountProbe for Probe<'_, '_> {
    fn mount_points(&self) -> std::io::Result<Vec<PathBuf>> {
        self.ctx.borrow().host.mount_points()
    }
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
        self.ctx.borrow().host.identity(path)
    }
    fn writable(&self, path: &Path, directory: bool) -> bool {
        let mut ctx = self.ctx.borrow_mut();
        let logical = path.strip_prefix(ctx.host.root());
        let logical = logical.map_or_else(|_| path.into(), |rest| Path::new("/").join(rest));
        let logical = logical.to_string_lossy();
        let flags: &[&str] = if directory { &["-w", "-x"] } else { &["-w"] };
        flags.iter().all(|flag| {
            let answer = ctx.user_capture(&["test", flag, &logical]);
            match answer.map(|output| output.status.code()) {
                Ok(Some(0)) => true,
                Ok(Some(1)) => false,
                failed => {
                    let why = failed.err().unwrap_or(format!("cannot test {logical}"));
                    self.failed.replace(Some(why));
                    false
                }
            }
        })
    }
}

/// The whole check of the release build target on the work root, write checks included.
/// `Some` is its refusal.
pub(super) fn release_check(ctx: &mut Ctx, root: &str) -> Result<Option<String>, String> {
    let points = ctx
        .host
        .mount_points()
        .map_err(|e| format!("the mount list cannot be read: {}", e.kind()))?;
    let mount = ctx.path(root);
    let probe = Probe {
        ctx: RefCell::new(ctx),
        failed: RefCell::new(None),
    };
    let verdict = verify(&mount, &Ok(points), &probe, true);
    match probe.failed.into_inner() {
        Some(why) => Err(why),
        None => Ok(verdict.err()),
    }
}

/// Why an unmounted work root must not be mounted over.
pub(super) fn occupied(ctx: &Ctx, root: &str) -> Result<Option<String>, String> {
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

/// The image's own row on the work root: the one this installer and the guide write.
fn image_row(ctx: &Ctx) -> Result<Option<fstab::Row>, String> {
    let target = fstab::clean(ctx.values.work_root());
    let mut found = rows(ctx)??.into_iter();
    Ok(found.rfind(|r| r.source == IMAGE && r.target == target))
}

fn discards(options: &str) -> bool {
    options.split(',').any(|option| option == "discard")
}

/// Whether the image is mounted without `discard`.
fn mounted_without(ctx: &mut Ctx) -> Result<bool, String> {
    match mounted(ctx, "SOURCE")? {
        Some(source) if is_image(ctx, &source)? => {
            Ok(!discards(&mounted(ctx, "OPTIONS")?.unwrap_or_default()))
        }
        _ => Ok(false),
    }
}

/// The row and what to run, when the image's row or its mount lacks `discard`: freed build
/// output would stay in the image.
pub(super) fn lacks_discard(ctx: &mut Ctx) -> Result<Option<String>, String> {
    let Some(row) = image_row(ctx)? else {
        return Ok(None);
    };
    if discards(&row.options) && !mounted_without(ctx)? {
        return Ok(None);
    }
    let user = ctx.user()?.name;
    let (host, root) = (&ctx.values.host, ctx.values.work_root());
    // The user and the work root are named: a computer set up by hand has neither saved.
    Ok(Some(format!(
        "fstab row \"{IMAGE} {root} ext4 {}\" or its mount lacks discard; run: sudo \
         \"$(command -v plangraph)\" host-setup apply --host {host} --user {user} --work-root {root} \
         --only workdisk --yes",
        row.options
    )))
}

/// Add `discard` to the image's own row and to its mount; nothing else changes.
pub(super) fn give_discard(ctx: &mut Ctx) -> Result<(), String> {
    if lacks_discard(ctx)?.is_none() {
        return Ok(());
    }
    let row = image_row(ctx)?.ok_or("the image's fstab row is gone")?;
    let before = format!("fstab options of the image were [{}]", row.options);
    ctx.undo("workdisk", &before)?;
    let target = row.target;
    let ours = |r: &fstab::Row| r.source == IMAGE && r.target == target;
    let with = |old: &str| {
        let kept = old
            .split(',')
            .filter(|o| !matches!(*o, "discard" | "nodiscard"));
        kept.chain(["discard"]).collect::<Vec<_>>().join(",")
    };
    if !discards(&row.options) {
        fstab::set_options(&ctx.path(TABLE), ours, with)
            .map_err(|e| format!("write {TABLE}: {e}"))?;
    }
    if mounted_without(ctx)? {
        let root = ctx.values.work_root().to_string();
        ctx.change(&["mount", "-o", "remount,discard", &root], &[])?;
    }
    Ok(())
}
