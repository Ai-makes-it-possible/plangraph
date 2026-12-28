//! Write one complete release folder and switch `current` to it in one step.

use super::{web_check, web_source};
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
/// Beside the site: the assets each release brought itself, one name a line.
const OWN: &str = "web-assets";

/// Reapply the inventory allowlist to the served and retained releases before a switch.
pub(super) fn sanitize_agents(site: &Path) -> io::Result<()> {
    let releases = site.join("releases");
    for folder in [site, &releases] {
        match fs::symlink_metadata(folder) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Err(io::Error::other("a release path is not a real folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    for release in fs::read_dir(&releases)? {
        let release = release?;
        if !release.file_type()?.is_dir() {
            continue;
        }
        let path = release.path().join("agents.json");
        let Some(bytes) = web_source::file(&path, "agents.json")? else {
            continue;
        };
        let Ok(mut data) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            fs::remove_file(path)?;
            continue;
        };
        let former = data.clone();
        if pg_worker_core::agents_web::retain_public(&mut data).is_none() {
            fs::remove_file(path)?;
        } else if data != former {
            crate::atomic::write_keeping_permissions(&path, data.to_string().as_bytes())?;
        }
    }
    Ok(())
}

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

    let current = site.join("current");
    let previous = fs::read_link(&current)
        .ok()
        .and_then(|target| Some(target.file_name()?.to_str()?.to_owned()));
    let kept = kept(&releases, previous.as_deref())?;
    let own = site.with_file_name(OWN);
    let all = carry(&releases, &own, &kept, files)?;

    let id = new_id(&releases, commit);
    let staged = releases.join(format!("{TEMPORARY}{id}"));
    directory(&staged)?;
    write(&staged, &all)?;
    stop(Step::Written)?;
    check(&staged, &all)?;
    stop(Step::Checked)?;
    sync(&staged)?;
    directory(&own)?;
    let names: Vec<&str> = files.keys().filter_map(|name| asset(name)).collect();
    crate::atomic::write(&own.join(&id), names.join("\n").as_bytes())?;
    stop(Step::Synced)?;
    fs::rename(&staged, releases.join(&id))?;
    fs::File::open(&releases)?.sync_all()?;
    stop(Step::Named)?;

    let link = site.join(format!("{LINK}{id}"));
    symlink(Path::new("releases").join(&id), &link)?;
    stop(Step::Linked)?;
    fs::rename(&link, &current)?;
    fs::File::open(site)?.sync_all()?;
    stop(Step::Switched)?;
    Ok(prune(&releases, &own, &id, &kept)
        .err()
        .map(|error| format!("old releases were not removed ({error})")))
}

/// A name that leads to a file below `assets/`.
fn asset(name: &str) -> Option<&str> {
    let below = name.strip_prefix("assets/")?;
    (!below.split('/').any(|part| matches!(part, "" | "." | ".."))).then_some(name)
}

/// The releases that stay beside the next one: the served one, then the newest.
fn kept(releases: &Path, served: Option<&str>) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(releases)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort_by(|a, b| b.cmp(a));
    if let Some(at) = names.iter().position(|name| Some(name.as_str()) == served) {
        names[..=at].rotate_right(1);
    }
    names.truncate(KEPT - 1);
    Ok(names)
}

/// `files` with the assets the kept releases brought, so that a page loaded from one of them
/// still finds its own after the switch.
fn carry(releases: &Path, own: &Path, kept: &[String], files: &Files) -> io::Result<Files> {
    let mut all = files.clone();
    for release in kept {
        let folder = releases.join(release);
        let names = match web_source::file(&own.join(release), "asset list")? {
            Some(list) => String::from_utf8_lossy(&list)
                .lines()
                .filter_map(asset)
                .map(str::to_owned)
                .collect(),
            // Without its list, everything it holds may be its own.
            None => {
                let mut found = Files::new();
                web_source::tree(&folder.join("assets"), "assets/", &[], "asset", &mut found)?;
                found.into_keys().collect::<Vec<_>>()
            }
        };
        for name in names {
            let Some(bytes) = web_source::file(&folder.join(&name), "asset")? else {
                continue;
            };
            if all.entry(name.clone()).or_insert_with(|| bytes.clone()) != &bytes {
                return Err(io::Error::other(format!(
                    "two releases hold {name} with different content"
                )));
            }
        }
    }
    Ok(all)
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

/// Compare what is on disk with what was composed, and the page with the files it names.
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
    if !files
        .get("index.html")
        .is_some_and(|page| String::from_utf8_lossy(page).contains("</html>"))
    {
        return Err(io::Error::other("index.html is missing or incomplete"));
    }
    if count != files.len() || web_check::missing(files, "index.html").is_some() {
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

/// Remove every release but the new one and the kept ones, and the lists of those gone.
fn prune(releases: &Path, own: &Path, current: &str, kept: &[String]) -> io::Result<()> {
    let stays = |name: &str| name == current || kept.iter().any(|other| other == name);
    for entry in fs::read_dir(releases)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || stays(&name) {
            continue;
        }
        // Renamed first, so that a stop never leaves half a release under its own id.
        let doomed = releases.join(format!("{TEMPORARY}{name}"));
        fs::rename(releases.join(&name), &doomed)?;
        fs::remove_dir_all(doomed)?;
    }
    for entry in fs::read_dir(own)? {
        let entry = entry?;
        if !stays(&entry.file_name().to_string_lossy()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "web_release_tests.rs"]
mod tests;
