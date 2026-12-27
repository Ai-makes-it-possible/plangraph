//! Publish settings with the live page and withdraw files if its privacy list is lost.
use super::{document, list, words, Inputs};
use chrono::Utc;
use std::{collections::BTreeMap, fs, io, path::Path};

const UNMASKED: &str = "the private word list cannot be read";
const NAME: &str = "settings.json";

/// The publisher's data file; `None` where the tree has no list. Why there is none otherwise.
pub(crate) fn published(
    tree: &Path,
    out: &Path,
    env: &BTreeMap<String, String>,
    found: &[(&str, Option<Vec<u8>>)],
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(words) = words(env) else {
        // The list may have been readable when this publication began.
        withdraw(out)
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

/// Without a readable word list no release, served or kept, may hold settings: they were
/// masked with a list that may no longer be complete.
pub(crate) fn withdraw_unmasked(out: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    if words(env).is_some() {
        return Ok(());
    }
    withdraw(out)
}

/// Remove the settings of every release folder. A link may lead into a folder that is not the
/// publisher's, so none is followed.
fn withdraw(out: &Path) -> io::Result<()> {
    let site = out.join("site");
    for folder in [&site, &site.join("releases")] {
        match fs::symlink_metadata(folder) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Err(io::Error::other("a release path is not a real folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    for release in fs::read_dir(site.join("releases"))? {
        let release = release?;
        if !release.file_type()?.is_dir() {
            continue;
        }
        match fs::remove_file(release.path().join(NAME)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}
