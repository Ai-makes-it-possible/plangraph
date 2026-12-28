//! Publish settings with the live page and withdraw files if its privacy list is lost.
use super::{document, list, words, Inputs};
use chrono::Utc;
use pg_worker_core::{private_words::PrivateWords, settings_report::project_inventory};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

const UNMASKED: &str = "the private word list cannot be read";
const NAME: &str = "settings.json";

/// The publisher's data file; `None` where the tree has no list. Why there is none otherwise.
pub(crate) fn published(
    tree: &Path,
    out: &Path,
    env: &BTreeMap<String, String>,
    found: &mut [(&str, Option<Vec<u8>>)],
) -> Result<Option<Vec<u8>>, &'static str> {
    let words = words(env);
    if let Some(bytes) = found
        .iter_mut()
        .find_map(|(name, bytes)| bytes.as_mut().filter(|_| *name == "agents.json"))
    {
        if let Ok(Some(projected)) = project_agents(bytes, words.as_ref()) {
            *bytes = projected;
        }
    }
    let Some(words) = words else {
        // The list may have been readable when this publication began.
        protect_releases(out, None)
            .map_err(|_| "the settings kept by earlier releases could not be withdrawn")?;
        return match tree.join(list::PATH).exists() {
            true => Err(UNMASKED),
            false => Ok(None),
        };
    };
    let previous = fs::read(out.join("site/current").join(NAME)).ok();
    let agents = found
        .iter()
        .find_map(|(name, bytes)| bytes.as_deref().filter(|_| *name == "agents.json"));
    let document = document(&Inputs {
        tree,
        env,
        agents,
        previous: previous.as_deref(),
        now: Utc::now(),
        words: &words,
    });
    Ok(document.map(|document| document.to_string().into_bytes()))
}

/// Recheck receipts in every existing release before a new publication can fail.
pub(crate) fn protect_published(out: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    protect_releases(out, words(env).as_ref())
}

/// Protect settings in every release folder, without following links.
fn protect_releases(out: &Path, words: Option<&PrivateWords>) -> io::Result<()> {
    let site = out.join("site");
    for folder in [&site, &site.join("releases")] {
        match fs::symlink_metadata(folder) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Err(io::Error::other("a release path is not a real folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let mut first_error = None;
    for release in fs::read_dir(site.join("releases"))? {
        let result = release.and_then(|release| {
            if !release.file_type()?.is_dir() {
                return Ok(());
            }
            let path = release.path();
            let settings = if words.is_none() {
                remove(&path.join(NAME))
            } else {
                Ok(())
            };
            settings.and(protect_agents(&path.join("agents.json"), words))
        });
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Apply the same receipt projection to new and retained inventories.
fn project_agents(
    bytes: &[u8],
    words: Option<&PrivateWords>,
) -> serde_json::Result<Option<Vec<u8>>> {
    let mut data: Value = serde_json::from_slice(bytes)?;
    project_inventory(&mut data, words)
        .then(|| serde_json::to_vec(&data))
        .transpose()
}

/// Replace a retained agent inventory atomically, removing an unusable inventory.
fn protect_agents(path: &Path, words: Option<&PrivateWords>) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return remove(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::read(path).map(|bytes| project_agents(&bytes, words)) {
        Ok(Ok(Some(bytes))) => {
            crate::atomic::write_keeping_permissions(path, &bytes).or_else(|_| remove(path))
        }
        Ok(Ok(None)) => Ok(()),
        _ => remove(path),
    }
}

/// Remove the file or link at this path if it still exists.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
