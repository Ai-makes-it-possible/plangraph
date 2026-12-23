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

/// A `src/main.rs` or `src/bin` file: its package's folder, its path there and the `src/bin` stem.
fn entry_point(path: &str) -> Option<(&str, &str, Option<&str>)> {
    let (package, file) = path.strip_prefix("rust/")?.split_once('/')?;
    let stem = file
        .strip_prefix("src/bin/")
        .and_then(|name| name.strip_suffix(".rs"))
        .filter(|name| !name.contains('/'));
    (stem.is_some() || file == "src/main.rs").then_some((package, file, stem))
}

/// Whether more than one changed entry point goes by `name`, whether or not each builds a program.
pub(super) fn shared(programs: &Programs, name: &str) -> bool {
    programs
        .keys()
        .filter_map(|path| entry_point(path))
        .filter(|(package, _, stem)| name.strip_prefix("bin:") == Some(stem.unwrap_or(package)))
        .nth(1)
        .is_some()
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
        let Some((package, file, stem)) = entry_point(path) else {
            continue;
        };
        let cargo = blob(repo, head, &format!("rust/{package}/Cargo.toml"), limit)?
            .and_then(|bytes| toml::from_str::<Cargo>(std::str::from_utf8(&bytes).ok()?).ok());
        let Some(cargo) = cargo else {
            // With no Cargo.toml to name it, a part's hosts stay with the file's own name.
            let target = format!("bin:{}", stem.unwrap_or(package));
            programs.entry(path.to_owned()).or_default().insert(target);
            continue;
        };
        let discovered = cargo.package.as_ref().and_then(|package| package.autobins) != Some(false);
        let default = stem
            .map(str::to_owned)
            .or_else(|| cargo.package.map(|package| package.name));
        let declared = cargo.bin.into_iter().find(|bin| match &bin.path {
            Some(path) => Path::new(path.trim_start_matches("./")) == Path::new(file),
            None => bin.name == default,
        });
        let program = match declared {
            Some(bin) => bin.name.or(default),
            None => default.filter(|_| discovered),
        };
        // A target goes by folder or file name, a part may name the one file.
        for key in [format!("bin:{}", stem.unwrap_or(package)), path.to_owned()] {
            programs
                .entry(key)
                .or_default()
                .extend(program.as_ref().map(|program| format!("bin:{program}")));
        }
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
    }

    /// Nothing at the path narrows nothing; a path that cannot be read is an error.
    #[test]
    fn a_missing_checkout_still_owes_its_targets() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file");
        std::fs::write(&file, "").unwrap();
        let unit = ["job.service".to_owned()];
        let ask = |repo: &std::path::Path| {
            owes(
                &unit,
                &[],
                Some(repo),
                "HEAD",
                true,
                Duration::from_secs(30),
            )
        };
        assert!(ask(&root.path().join("absent")).unwrap());
        ask(&file.join("below")).unwrap_err();
    }
}
