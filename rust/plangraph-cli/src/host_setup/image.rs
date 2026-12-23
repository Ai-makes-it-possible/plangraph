//! The installer's own image: made whole, recorded by its UUID and verified before use.
use super::host::look;
use super::Ctx;
use crate::atomic;

pub(super) const IMAGE: &str = "/var/lib/plangraph-work.img";
/// The UUID of the file system this installer made in the image.
pub(super) const RECORD: &str = "/var/lib/plangraph-work.img.uuid";
const MIN_IMAGE_GB: u64 = 40;

/// The `(size, free)` bytes of the file system that holds `path`.
pub(super) fn space(ctx: &mut Ctx, path: &str) -> Result<(u64, u64), String> {
    let text = ctx
        .answer(&["df", "-B1", "--output=size,avail", path])?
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

/// The recorded UUID; `None` only when there is no record.
pub(super) fn recorded(ctx: &Ctx) -> Result<Option<String>, String> {
    match std::fs::read_to_string(ctx.path(RECORD)) {
        Ok(text) => Ok(Some(text.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{RECORD}: {}", e.kind())),
    }
}

/// One read; empty when the file system gave none.
fn read_uuid(ctx: &mut Ctx, path: &str) -> Result<String, String> {
    Ok(ctx
        .answer(&["blkid", "-p", "-s", "UUID", "-o", "value", path])?
        .unwrap_or_default())
}

/// An image that is there is used only as the recorded one, and is never written to.
pub(super) fn verify(ctx: &mut Ctx) -> Result<(), String> {
    let recorded = recorded(ctx)?.ok_or(format!("{RECORD} is absent"))?;
    let stat = ctx.answer(&["stat", "-c", "%F:%u:%a", IMAGE])?;
    if stat.as_deref() != Some("regular file:0:600") {
        return Err("foreign image: not a root-owned 0600 file, nothing written".into());
    }
    let kind = ctx.answer(&["blkid", "-p", "-s", "TYPE", "-o", "value", IMAGE])?;
    if kind.as_deref() != Some("ext4") {
        return Err("foreign image: not ext4, nothing written".into());
    }
    let uuid = read_uuid(ctx, IMAGE)?;
    if uuid.is_empty() || uuid != recorded {
        return Err(format!("the image is not the file system in {RECORD}"));
    }
    Ok(())
}

/// Make the image under a temporary name, owned inside by the fleet user, and publish it whole.
pub(super) fn make(ctx: &mut Ctx) -> Result<(), String> {
    let gb = match ctx.image_gb {
        Some(gb) => gb,
        // Free space that leaves 20 percent. Under WSL the image counts against C:.
        None => {
            let disk = if ctx.wsl { "/mnt/c" } else { "/var/lib" };
            let (size, free) = space(ctx, disk)?;
            free.saturating_sub(size / 5 + (1 << 30)) >> 30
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

/// Whether anything is at the image's place.
pub(super) fn there(ctx: &Ctx) -> Result<bool, String> {
    Ok(look(&ctx.path(IMAGE), IMAGE)?.is_some())
}
