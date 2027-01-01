//! Count the test programs of the affected Rust plan from a pinned tree, and find the packages the
//! archive jobs leave out.
use super::{affected_rust, Result};
use crate::fast_check_packages::Tree;
use std::path::Path;

/// Cargo test programs a unit-test step of the crate in `dir` starts: its library and each binary.
pub(crate) fn unit_programs(dir: &Path) -> usize {
    let src = dir.join("src");
    let bins = std::fs::read_dir(src.join("bin")).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|entry| {
                let path = entry.path();
                path.extension().is_some_and(|ext| ext == "rs") || path.join("main.rs").is_file()
            })
            .count()
    });
    usize::from(src.join("lib.rs").is_file()) + usize::from(src.join("main.rs").is_file()) + bins
}

/// Binaries a manifest declares with a path outside the layout `unit_programs` counts.
fn declared_bins(tree: &Tree, manifest: &str) -> usize {
    let Ok(doc) = tree.read(manifest).map(|text| text.parse::<toml::Value>()) else {
        return 0;
    };
    doc.ok()
        .and_then(|doc| doc.get("bin").and_then(toml::Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter(|bin| {
            bin.get("path")
                .and_then(toml::Value::as_str)
                .is_some_and(|path| path != "src/main.rs" && !path.starts_with("src/bin/"))
        })
        .count()
}

/// Test programs the affected plan for `paths` starts: one per named integration target and, for a
/// package with unit tests, its library and binaries, the manifest-declared ones included. The
/// package list comes from the regular manifests of `tree`, never from the checkout's links. The
/// count never runs a script of the checkout, so the trusted selector may call it on a pull request;
/// it leaves out the tests that only a reference lookup (`tools/preflight.py`) would add, so it is a
/// lower bound. An unreadable plan is an error.
pub(crate) fn rust_test_programs(root: &Path, tree: &str, paths: &[String]) -> Result<usize> {
    let tree = Tree::open(root, tree)?;
    let mut programs = 0;
    for package in tree.packages(paths, true, false)? {
        let owner = package.manifest.trim_end_matches("/Cargo.toml");
        let selection = affected_rust::targets(root, owner, paths.iter());
        programs += selection.integration.len();
        if !selection.unit.is_empty() {
            programs +=
                (unit_programs(&root.join(owner)) + declared_bins(&tree, &package.manifest)).max(1);
        }
    }
    Ok(programs)
}

/// Whether an affected package is one the archive jobs do not run, so that a widened plan keeps its steps.
pub(crate) fn runs_outside_archive(root: &Path, tree: &str, paths: &[String]) -> Result<bool> {
    let packages = Tree::open(root, tree)?.packages(paths, false, false)?;
    Ok(packages.iter().any(|package| !package.archive_covers()))
}

#[cfg(test)]
#[path = "fast_check_count_tests.rs"]
mod tests;
