//! Select only registry compiler units from a leased Cargo target.
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

pub(super) fn entries(source: &Path, registry: &Path) -> io::Result<Vec<PathBuf>> {
    let mut selected = Vec::new();
    for profile in ["debug", "release"] {
        let profile = Path::new(profile);
        if !source
            .join(profile)
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir())
        {
            continue;
        }
        // Cargo keeps each unit's outputs and fingerprint together in the build-dir layout.
        for package in dirs(&source.join(profile).join("build"))? {
            for unit in dirs(&package)? {
                let relative = unit.strip_prefix(source).map_err(io::Error::other)?;
                if files(&unit.join("out"))?
                    .iter()
                    .any(|path| registry_unit(path, registry))
                    && flat(&unit.join("out"))?
                    && flat(&unit.join("fingerprint"))?
                    && fs::read_dir(&unit)?.count() == 2
                {
                    selected.push(relative.to_path_buf());
                }
            }
        }
    }
    Ok(selected)
}

// Rustc lists its source inputs on the first dep-info rule. Unknown formats, generated source,
// external paths and local package source are cold. Never copy incremental state or executables
// from the profile root.
fn registry_unit(path: &Path, registry: &Path) -> bool {
    if path.extension().is_none_or(|ext| ext != "d") {
        return false;
    }
    let Ok(dep_info) = fs::read_to_string(path) else {
        return false;
    };
    let Some((_, inputs)) = dep_info
        .lines()
        .next()
        .and_then(|line| line.split_once(": "))
    else {
        return false;
    };
    !inputs.is_empty()
        && inputs.split_ascii_whitespace().all(|input| {
            Path::new(input)
                .strip_prefix(registry)
                .is_ok_and(|relative| {
                    relative.components().count() >= 3
                        && relative
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)))
                })
        })
}

fn children(path: &Path, keep: impl Fn(fs::FileType) -> bool) -> io::Result<Vec<PathBuf>> {
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Ok(vec![]);
    }
    fs::read_dir(path)?
        .filter_map(|entry| {
            let row = entry.and_then(|entry| Ok(keep(entry.file_type()?).then(|| entry.path())));
            row.transpose()
        })
        .collect()
}

fn dirs(path: &Path) -> io::Result<Vec<PathBuf>> {
    children(path, |kind| kind.is_dir())
}

fn files(path: &Path) -> io::Result<Vec<PathBuf>> {
    children(path, |kind| kind.is_file())
}

fn flat(path: &Path) -> io::Result<bool> {
    Ok(path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && files(path)?.len() == fs::read_dir(path)?.count())
}
