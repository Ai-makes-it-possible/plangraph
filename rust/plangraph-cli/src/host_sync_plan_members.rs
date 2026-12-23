//! The members of the release workspace, read from one commit with Git alone.
use crate::deploy_manifest::stamp::git;
use regex::Regex;
use std::{collections::BTreeMap, io, path::Path};

const WORKSPACE: &str = "rust/Cargo.toml";

/// The manifest text of every member of the workspace at `head`, by its directory under `rust`.
/// A `*` stands for any part of one directory name. `exclude` drops what a pattern matched; a
/// member named literally stays, as in cargo. A member without a manifest is refused.
pub(super) fn manifests(repo: &Path, head: &str) -> io::Result<BTreeMap<String, String>> {
    let show = |path: &str| git(repo, &["show", &format!("{head}:{path}")]);
    let root: toml::Table = show(WORKSPACE)?.parse().map_err(io::Error::other)?;
    let list = |key: &str| -> Option<Vec<String>> {
        let entries = root.get("workspace")?.get(key)?.as_array()?;
        let entry = |value: &toml::Value| {
            let path = value.as_str()?.trim_start_matches("./");
            Some(path.trim_end_matches('/').to_owned())
        };
        entries.iter().map(entry).collect()
    };
    let members = list("members").ok_or_else(|| {
        io::Error::other(format!("{WORKSPACE} lists no workspace members at {head}"))
    })?;
    let excluded = list("exclude").unwrap_or_default();
    let tree = git(repo, &["ls-tree", "-r", "--name-only", head, "--", "rust"])?;
    let files: Vec<&str> = tree
        .lines()
        .filter_map(|p| p.strip_prefix("rust/"))
        .collect();
    let dirs = files
        .iter()
        .flat_map(|file| file.match_indices('/').map(|(end, _)| &file[..end]));
    let dirs: std::collections::BTreeSet<&str> = dirs.collect();
    let mut found = BTreeMap::new();
    for member in members {
        let matched: Vec<&str> = if member.contains('*') {
            let pattern = regex::escape(&member).replace(r"\*", "[^/]*");
            let pattern = Regex::new(&format!("^{pattern}$")).map_err(io::Error::other)?;
            let kept = |dir: &&str| {
                pattern.is_match(dir) && !excluded.iter().any(|out| Path::new(dir).starts_with(out))
            };
            dirs.iter().copied().filter(kept).collect()
        } else {
            vec![member.as_str()]
        };
        for dir in matched {
            let manifest = format!("{dir}/Cargo.toml");
            if !files.contains(&manifest.as_str()) {
                return Err(io::Error::other(format!(
                    "release workspace member {dir} has no Cargo.toml at {head}"
                )));
            }
            found.insert(dir.to_owned(), show(&format!("rust/{manifest}"))?);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::manifests;
    use std::{fs, io, path::Path, process::Command};

    /// Read the members of a commit that holds `workspace` and a manifest in each of `crates`.
    fn members(workspace: &str, crates: &[&str]) -> io::Result<Vec<String>> {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path();
        let git = |args: &[&str]| {
            let mut command = Command::new("git");
            pg_worker_core::git_test_support::configure(&mut command, repo);
            let output = command.args(args).output().unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(&repo.join("rust/Cargo.toml"), workspace);
        for dir in crates {
            write(&repo.join("rust").join(dir).join("Cargo.toml"), "# crate\n");
        }
        write(&repo.join("rust/loose/src/lib.rs"), "");
        git(&["init", "-q"]);
        git(&["add", "rust"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "workspace",
        ]);
        Ok(manifests(repo, "HEAD")?.into_keys().collect())
    }

    #[test]
    fn a_pattern_covers_one_level_and_exclude_drops_from_it() {
        let found = members(
            "[workspace]\nmembers = [\"a/\", \"tools/*\", \"skip/kept\"]\nexclude = [\"tools/out\", \"skip\"]\n",
            &["a", "tools/in", "tools/out", "tools/in/deeper", "skip/kept", "other"],
        )
        .unwrap();
        assert_eq!(found, ["a", "skip/kept", "tools/in"]);
    }

    #[test]
    fn a_member_without_a_manifest_is_refused_by_name() {
        for (list, name) in [("\"a\", \"gone\"", "gone"), ("\"a\", \"loo*\"", "loose")] {
            let workspace = format!("[workspace]\nmembers = [{list}]\n");
            let error = members(&workspace, &["a"]).unwrap_err().to_string();
            let wanted = format!("release workspace member {name} has no Cargo.toml");
            assert!(error.contains(&wanted), "{error}");
        }
        let error = members("[package]\nname = \"a\"\n", &[]).unwrap_err();
        assert!(
            error.to_string().contains("lists no workspace members"),
            "{error}"
        );
    }
}
