//! The members of the release workspace, read from one commit with Git alone.
use crate::deploy_manifest::stamp::git;
use std::{collections::BTreeMap, io, path::Path};

const WORKSPACE: &str = "rust/Cargo.toml";
const PATTERN: [char; 6] = ['*', '?', '[', ']', '{', '}'];

/// The folders under `rust` that the workspace manifest lists as members. A pattern in `members`
/// or `exclude` is refused: only Cargo expands one, and a build-host consumer may have none.
/// A listed folder stays a member whatever `exclude` says, as in Cargo.
fn names(manifest: &str) -> io::Result<Vec<String>> {
    let root: toml::Table = manifest.parse().map_err(io::Error::other)?;
    let list = |key: &str| -> Option<Vec<String>> {
        let entries = root.get("workspace")?.get(key)?.as_array()?;
        let entry = |value: &toml::Value| {
            let path = value.as_str()?.trim_start_matches("./");
            Some(path.trim_end_matches('/').to_owned())
        };
        entries.iter().map(entry).collect()
    };
    let members = list("members")
        .ok_or_else(|| io::Error::other(format!("{WORKSPACE} lists no workspace members")))?;
    let excluded = list("exclude").unwrap_or_default();
    let mut entries = members.iter().chain(&excluded);
    if let Some(pattern) = entries.find(|entry| entry.contains(PATTERN)) {
        return Err(io::Error::other(format!(
            "workspace member pattern {pattern} is not supported, write the folder name"
        )));
    }
    Ok(members)
}

/// The manifest text of every member of the workspace at `head`, by its directory under `rust`.
/// A member without a manifest is refused.
pub(super) fn manifests(repo: &Path, head: &str) -> io::Result<BTreeMap<String, String>> {
    let show = |path: &str| git(repo, &["show", &format!("{head}:{path}")]);
    let members = names(&show(WORKSPACE)?)?;
    let tree = git(repo, &["ls-tree", "-r", "--name-only", head, "--", "rust"])?;
    let mut found = BTreeMap::new();
    for dir in members {
        let manifest = format!("rust/{dir}/Cargo.toml");
        if !tree.lines().any(|path| path == manifest) {
            return Err(io::Error::other(format!(
                "release workspace member {dir} has no Cargo.toml at {head}"
            )));
        }
        found.insert(dir, show(&manifest)?);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::{manifests, names, WORKSPACE};
    use crate::deploy_manifest::scan::workspace_metadata;
    use std::{collections::BTreeSet, fs, io, path::Path, process::Command};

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
    fn only_listed_folders_are_read_and_a_listed_folder_beats_exclude() {
        let found = members(
            "[workspace]\nmembers = [\"a/\", \"./tools/in\"]\nexclude = [\"tools\"]\n",
            &["a", "tools/in", "other"],
        )
        .unwrap();
        assert_eq!(found, ["a", "tools/in"]);
    }

    #[test]
    fn a_member_without_a_manifest_is_refused_by_name() {
        let error = members("[workspace]\nmembers = [\"a\", \"gone\"]\n", &["a"]).unwrap_err();
        let wanted = "release workspace member gone has no Cargo.toml";
        assert!(error.to_string().contains(wanted), "{error}");
        let error = members("[package]\nname = \"a\"\n", &[]).unwrap_err();
        assert!(
            error.to_string().contains("lists no workspace members"),
            "{error}"
        );
    }

    #[test]
    fn a_member_or_exclude_pattern_is_refused() {
        let patterns = [
            "crates/tool-[ab]",
            "deep/**/inner",
            "tools/*",
            "a?",
            "a[",
            "a]",
            "a{",
            "a}",
        ];
        for pattern in patterns {
            for workspace in [
                format!("[workspace]\nmembers = [\"a\", \"{pattern}\"]\n"),
                format!("[workspace]\nmembers = [\"a\"]\nexclude = [\"{pattern}\"]\n"),
            ] {
                let error = names(&workspace).unwrap_err().to_string();
                let wanted = format!(
                    "workspace member pattern {pattern} is not supported, write the folder name"
                );
                assert_eq!(error, wanted);
            }
        }
    }

    /// A pattern or an implicit member in this repository fails here and not on a host.
    #[test]
    fn this_workspace_names_the_members_cargo_finds() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let metadata = workspace_metadata(&repo, &cargo, None).unwrap();
        let root = Path::new(metadata["workspace_root"].as_str().unwrap());
        let packages = metadata["packages"].as_array().unwrap();
        let found: BTreeSet<String> = packages
            .iter()
            .map(|package| {
                let manifest = Path::new(package["manifest_path"].as_str().unwrap());
                let folder = manifest.parent().unwrap().strip_prefix(root).unwrap();
                folder.to_str().unwrap().to_owned()
            })
            .collect();
        let manifest = fs::read_to_string(repo.join(WORKSPACE)).unwrap();
        let read: BTreeSet<String> = names(&manifest).unwrap().into_iter().collect();
        assert_eq!(read, found);
    }
}
