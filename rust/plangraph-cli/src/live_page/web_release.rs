//! Write one complete release folder and switch `current` to it in one step.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};

/// Release content by path relative to the release folder, so it can hold only regular files.
pub(super) type Files = BTreeMap<String, Vec<u8>>;

/// The points at which a stopped run can leave the site folder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Written,
    Checked,
    Synced,
    Named,
    Linked,
    Switched,
}

const KEPT: usize = 3;
pub(super) const TEMPORARY: &str = ".tmp-";
const LINK: &str = ".current-";

/// Publish `files` under `site/releases` and point `site/current` at them.
/// The caller holds the publication lock. Returns why old releases could not be removed.
pub(super) fn publish(
    site: &Path,
    commit: &str,
    files: &Files,
    stop: &dyn Fn(Step) -> io::Result<()>,
) -> io::Result<Option<String>> {
    let releases = site.join("releases");
    directory(site)?;
    directory(&releases)?;
    sweep(&releases, TEMPORARY)?;
    sweep(site, LINK)?;

    let id = new_id(&releases, commit);
    let staged = releases.join(format!("{TEMPORARY}{id}"));
    directory(&staged)?;
    write(&staged, files)?;
    stop(Step::Written)?;
    check(&staged, files)?;
    stop(Step::Checked)?;
    sync(&staged)?;
    stop(Step::Synced)?;
    fs::rename(&staged, releases.join(&id))?;
    fs::File::open(&releases)?.sync_all()?;
    stop(Step::Named)?;

    let current = site.join("current");
    let previous = fs::read_link(&current)
        .ok()
        .and_then(|target| Some(target.file_name()?.to_str()?.to_owned()));
    let link = site.join(format!("{LINK}{id}"));
    symlink(Path::new("releases").join(&id), &link)?;
    stop(Step::Linked)?;
    fs::rename(&link, &current)?;
    fs::File::open(site)?.sync_all()?;
    stop(Step::Switched)?;
    Ok(prune(&releases, &id, previous.as_deref())
        .err()
        .map(|error| format!("old releases were not removed ({error})")))
}

/// Time plus short commit, with a counter should both ever repeat.
fn new_id(releases: &Path, commit: &str) -> String {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.6fZ");
    let mut id = format!("{stamp}-{commit}");
    let mut next = 1;
    while fs::symlink_metadata(releases.join(&id)).is_ok() {
        id = format!("{stamp}-{commit}-{next}");
        next += 1;
    }
    id
}

/// Create a folder the web server can read, or accept an existing real one.
fn directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(io::Error::other("a release path is not a real folder")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(path)?,
        Err(error) => return Err(error),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

/// Write every file with modes that do not depend on the umask.
pub(super) fn write(root: &Path, files: &Files) -> io::Result<()> {
    for (name, bytes) in files {
        let mut path = root.to_owned();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            if matches!(part, "" | "." | "..") {
                return Err(io::Error::other("unsafe release file name"));
            }
            path.push(part);
            if parts.peek().is_some() {
                directory(&path)?;
            }
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// List a folder tree without following links: folders first, then what is in them.
fn walk(root: &Path, found: &mut Vec<(PathBuf, fs::Metadata)>) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        let is_dir = metadata.is_dir();
        found.push((path.clone(), metadata));
        if is_dir {
            walk(&path, found)?;
        }
    }
    Ok(())
}

/// Compare what is on disk with what was composed, and the page with the assets it names.
fn check(root: &Path, files: &Files) -> io::Result<()> {
    let mut found = Vec::new();
    walk(root, &mut found)?;
    let mut count = 0;
    for (path, metadata) in found {
        if metadata.is_dir() {
            continue;
        }
        let expected = path
            .strip_prefix(root)
            .ok()
            .and_then(|name| files.get(name.to_str()?));
        if !metadata.is_file() || expected.is_none_or(|bytes| bytes.len() as u64 != metadata.len())
        {
            return Err(io::Error::other("staged release differs from its sources"));
        }
        count += 1;
    }
    let page = files
        .get("index.html")
        .map(|bytes| String::from_utf8_lossy(bytes))
        .filter(|page| page.contains("</html>"))
        .ok_or_else(|| io::Error::other("index.html is missing or incomplete"))?;
    let assets = page
        .split("\"./")
        .skip(1)
        .filter_map(|rest| rest.split_once('"'))
        .map(|(name, _)| name)
        .filter(|name| name.starts_with("assets/"));
    if count != files.len() || !assets.into_iter().all(|name| files.contains_key(name)) {
        return Err(io::Error::other("the release lacks a file"));
    }
    Ok(())
}

/// Flush the files and then the folders that name them.
pub(super) fn sync(root: &Path) -> io::Result<()> {
    let mut found = Vec::new();
    walk(root, &mut found)?;
    for (path, _) in found.iter().rev() {
        fs::File::open(path)?.sync_all()?;
    }
    fs::File::open(root)?.sync_all()
}

/// Remove what a stopped run left behind.
pub(super) fn sweep(dir: &Path, prefix: &str) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with(prefix) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Keep the served release, the one served before it and the newest of the rest.
fn prune(releases: &Path, current: &str, previous: Option<&str>) -> io::Result<()> {
    let mut names = Vec::new();
    for entry in fs::read_dir(releases)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort_by(|a, b| b.cmp(a));
    let mut kept = vec![current];
    let served = previous.filter(|name| names.iter().any(|other| other == name));
    kept.extend(served.filter(|name| *name != current));
    for name in &names {
        if kept.len() < KEPT && !kept.contains(&name.as_str()) {
            kept.push(name);
        }
    }
    for name in names.iter().filter(|name| !kept.contains(&name.as_str())) {
        // Renamed first, so that a stop never leaves half a release under its own id.
        let doomed = releases.join(format!("{TEMPORARY}{name}"));
        fs::rename(releases.join(name), &doomed)?;
        fs::remove_dir_all(doomed)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "web_release_tests.rs"]
mod tests;
