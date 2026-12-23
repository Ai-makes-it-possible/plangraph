//! What the gate reads at the pinned commit: the deploy manifest and the programs entry points build.
use crate::deploy_manifest::stamp::committed_blob_within;
use crate::deploy_manifest::{Manifest, MANIFEST_PATH};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::Duration,
};

/// `bin:` targets named after a directory or file, to the `bin:` targets Cargo builds from them.
pub(super) type Programs = BTreeMap<String, BTreeSet<String>>;

fn blob(
    repo: Option<&Path>,
    head: Option<&str>,
    path: &str,
    limit: Duration,
) -> io::Result<Option<Vec<u8>>> {
    match repo.zip(head) {
        Some((repo, head)) => committed_blob_within(repo, head, path, limit),
        None => Ok(None),
    }
}

/// A manifest this binary cannot read narrows nothing.
pub(super) fn manifest(
    repo: Option<&Path>,
    head: Option<&str>,
    limit: Duration,
) -> io::Result<Option<Manifest>> {
    Ok(blob(repo, head, MANIFEST_PATH, limit)?
        .and_then(|bytes| Manifest::parse(std::str::from_utf8(&bytes).ok()?).ok()))
}

#[derive(Deserialize)]
struct Cargo {
    package: Option<Package>,
    #[serde(default)]
    bin: Vec<Bin>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    autobins: Option<bool>,
}

#[derive(Deserialize)]
struct Bin {
    name: Option<String>,
    path: Option<String>,
}

/// Name each added entry point as its package's Cargo.toml does: the `[[bin]]` of that file, else
/// the package for `src/main.rs` and the file stem under `src/bin`. With `autobins = false` an
/// undeclared file builds nothing.
pub(super) fn programs(
    changes: &[Value],
    repo: Option<&Path>,
    head: Option<&str>,
    limit: Duration,
) -> io::Result<Programs> {
    let mut programs = Programs::new();
    for change in changes {
        let path = match change.as_str() {
            Some(path) => path,
            None if change[0] == "A" => change[1].as_str().unwrap_or_default(),
            None => continue,
        };
        let Some((package, file)) = path
            .strip_prefix("rust/")
            .and_then(|rest| rest.split_once('/'))
        else {
            continue;
        };
        let stem = file
            .strip_prefix("src/bin/")
            .and_then(|name| name.strip_suffix(".rs"))
            .filter(|name| !name.contains('/'));
        if stem.is_none() && file != "src/main.rs" {
            continue;
        }
        let cargo = blob(repo, head, &format!("rust/{package}/Cargo.toml"), limit)?
            .and_then(|bytes| toml::from_str::<Cargo>(std::str::from_utf8(&bytes).ok()?).ok());
        let Some(cargo) = cargo else {
            continue;
        };
        let discovered = cargo.package.as_ref().and_then(|package| package.autobins) != Some(false);
        let default = stem
            .map(str::to_owned)
            .or_else(|| cargo.package.map(|package| package.name));
        let declared = cargo.bin.into_iter().find(|bin| match &bin.path {
            Some(path) => path == file,
            None => bin.name == default,
        });
        let program = match declared {
            Some(bin) => bin.name.or(default),
            None => default.filter(|_| discovered),
        };
        programs
            .entry(format!("bin:{}", stem.unwrap_or(package)))
            .or_default()
            .extend(program.map(|program| format!("bin:{program}")));
    }
    Ok(programs)
}

/// The targets under the names their programs are installed with.
pub(super) fn built<'a>(
    targets: impl IntoIterator<Item = &'a String>,
    programs: &Programs,
) -> BTreeSet<String> {
    targets
        .into_iter()
        .flat_map(|target| {
            programs
                .get(target)
                .cloned()
                .unwrap_or_else(|| BTreeSet::from([target.clone()]))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::owes;
    use crate::deploy_manifest::stamp::commit_time_within;
    use pg_worker_core::git_test_support;
    use std::time::Duration;

    #[test]
    fn a_git_read_that_runs_out_is_an_error_and_no_target_reads_nothing() {
        let root = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["commit", "-qm", "fixture", "--allow-empty"],
        ] {
            let output = git_test_support::command(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        let ask =
            |targets: &[String], limit| owes(targets, &[], Some(root.path()), "HEAD", true, limit);
        let unit = ["job.service".to_owned()];
        assert!(ask(&unit, Duration::from_secs(30)).unwrap());
        assert_eq!(
            ask(&unit, Duration::ZERO).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(!ask(&[], Duration::ZERO).unwrap());
        let limit = Duration::from_secs(30);
        assert!(commit_time_within(root.path(), &"0".repeat(40), limit).is_err());
    }
}
