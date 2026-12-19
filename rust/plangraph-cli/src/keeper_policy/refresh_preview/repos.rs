//! Project live Git refs into disposable repositories before the Keeper fetches them.
use pg_worker_core::host_command::{capture, capture_with_environment_until};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;

pub(super) struct Repositories<'a> {
    root: &'a Path,
    projected: BTreeMap<PathBuf, PathBuf>,
}

impl<'a> Repositories<'a> {
    /// Prepare isolated destinations for the repositories that the private Keeper can access.
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            projected: BTreeMap::new(),
        }
    }

    /// Replace verifier checkout paths in a copy of the Keeper configuration.
    pub(super) fn project(&mut self, config: &mut Value) -> Result<()> {
        if let Some(repos) = config["repos"].as_object_mut() {
            for (project, entry) in repos {
                let path = if entry.is_string() {
                    entry
                } else {
                    entry
                        .as_object_mut()
                        .and_then(|entry| entry.get_mut("path"))
                        .ok_or("invalid Keeper repository path")?
                };
                let source = path.as_str().ok_or("invalid Keeper repository path")?;
                *path = Value::String(
                    self.checkout(Path::new(source), project)?
                        .display()
                        .to_string(),
                );
            }
        }
        if let Some(ci) = config["ci"].as_object_mut() {
            for (project, entry) in ci {
                if let Some(path) = entry.as_str().filter(|path| Path::new(path).is_dir()) {
                    *entry = Value::String(
                        self.checkout(Path::new(path), project)?
                            .display()
                            .to_string(),
                    );
                }
            }
        }
        if let Some(file) = config["decisions_file"].as_str() {
            let file = absolute(Path::new(file))?;
            let cloned = self.decisions(&file)?;
            config["decisions_file"] = Value::String(cloned.display().to_string());
        }
        Ok(())
    }

    /// Locate the decisions document inside its private checkout, even when it is absent locally.
    fn decisions(&mut self, file: &Path) -> Result<PathBuf> {
        let resolved = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        let file = resolved.as_path();
        let parent = file
            .parent()
            .ok_or("invalid decisions path in Keeper config")?;
        if !parent.is_dir() {
            return Ok(self.root.join("unavailable-decisions.md"));
        }
        let Ok(locate) = git(parent, &["rev-parse", "--show-toplevel"]) else {
            return Ok(self.root.join("unavailable-decisions.md"));
        };
        if !locate.status.success() {
            return Ok(self.root.join("unavailable-decisions.md"));
        }
        let source = PathBuf::from(line(&locate)?);
        let relative = file
            .strip_prefix(&source)
            .map_err(|_| "decisions document is outside its Git checkout")?;
        let dest = self.checkout(&source, "decisions")?.join(relative);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|_| "cannot prepare the private decisions path")?;
        }
        Ok(dest)
    }

    /// Reuse one private projection for each source path, including aliases.
    fn checkout(&mut self, path: &Path, project: &str) -> Result<PathBuf> {
        let path = absolute(path)?;
        let source = path.canonicalize().unwrap_or(path);
        if let Some(path) = self.projected.get(&source) {
            return Ok(path.clone());
        }
        let dest = self.root.join(self.projected.len().to_string());
        let metadata = git(
            &source,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
        );
        if let Ok(metadata) = metadata {
            if metadata.status.success() {
                let objects = line(&metadata)?;
                if let Err(error) = mirror(&source, &dest, objects) {
                    if dest.exists() {
                        fs::remove_dir_all(&dest)
                            .map_err(|_| "cannot discard incomplete private checkout")?;
                    }
                    eprintln!(
                        "keeper-policy merge-refresh: cannot prepare repository {project}: {error}"
                    );
                }
            }
        }
        self.projected.insert(source, dest.clone());
        Ok(dest)
    }
}

/// Retain all ref namespaces and share object reads through Git alternates.
fn mirror(source: &Path, dest: &Path, objects: &str) -> Result<()> {
    fs::create_dir(dest).map_err(|_| "cannot create private checkout")?;
    check(
        git(dest, &["init", "--quiet", "--template="])?,
        "initialize private checkout",
    )?;
    if objects.contains(['\n', '\r']) {
        return Err("invalid alternate object directory".into());
    }
    fs::write(
        dest.join(".git/objects/info/alternates"),
        format!("{objects}\n"),
    )
    .map_err(|_| "cannot register read-only source objects")?;
    let shallow = git(
        source,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "shallow",
        ],
    )?;
    if shallow.status.success() && Path::new(line(&shallow)?).is_file() {
        let boundary = fs::read(line(&shallow)?).map_err(|_| "cannot read shallow boundary")?;
        fs::write(dest.join(".git/shallow"), boundary)
            .map_err(|_| "cannot copy shallow boundary")?;
    }
    copy_refs(source, dest)?;
    let head = git(source, &["symbolic-ref", "--quiet", "HEAD"])?;
    if head.status.success() {
        check(
            git(dest, &["symbolic-ref", "HEAD", line(&head)?])?,
            "copy symbolic HEAD",
        )?;
    } else {
        let oid = check(git(source, &["rev-parse", "HEAD"])?, "read detached HEAD")?;
        check(
            git(dest, &["update-ref", "--no-deref", "HEAD", line(&oid)?])?,
            "copy detached HEAD",
        )?;
    }
    copy_remotes(source, dest)
}

/// Keep symbolic tracking refs pointing to the same branches after a private fetch.
fn copy_refs(source: &Path, dest: &Path) -> Result<()> {
    let refs = check(
        git(
            source,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname) %(symref)",
            ],
        )?,
        "read source refs",
    )?;
    let refs = std::str::from_utf8(&refs.stdout).map_err(|_| "source refs are not UTF-8")?;
    let mut input = tempfile::tempfile().map_err(|_| "cannot stage the private ref inventory")?;
    for row in refs.lines() {
        let (reference, rest) = row.split_once(' ').ok_or("invalid source ref")?;
        let (oid, symbolic) = rest.split_once(' ').ok_or("invalid source ref")?;
        if symbolic.is_empty() {
            writeln!(input, "create {reference} {oid}")
                .map_err(|_| "cannot stage the private ref inventory")?;
        } else {
            check(
                git(dest, &["symbolic-ref", reference, symbolic])?,
                "copy symbolic ref",
            )?;
        }
    }
    std::io::Seek::rewind(&mut input).map_err(|_| "cannot rewind the private ref inventory")?;
    let mut update = Command::new("git");
    update
        .current_dir(dest)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::from(input));
    let result =
        capture_with_environment_until(&mut update, Instant::now() + Duration::from_secs(20))
            .map_err(|_| "cannot copy source refs")?;
    check(result, "copy source refs")?;
    Ok(())
}

/// Copy only fetch configuration into the private checkout.
fn copy_remotes(source: &Path, dest: &Path) -> Result<()> {
    let output = git(
        source,
        &[
            "config",
            "--null",
            "--get-regexp",
            "^remote\\..*\\.(url|fetch)$",
        ],
    )?;
    if output.status.code() == Some(1) {
        return Ok(());
    }
    let output = check(output, "read configured remotes")?;
    let text = std::str::from_utf8(&output.stdout).map_err(|_| "remote settings are not UTF-8")?;
    let mut config = OpenOptions::new()
        .append(true)
        .open(dest.join(".git/config"))
        .map_err(|_| "cannot open private Git configuration")?;
    for row in text.split_terminator('\0') {
        let (key, value) = row.split_once('\n').ok_or("invalid remote setting")?;
        let (name, field) = key
            .strip_prefix("remote.")
            .and_then(|key| key.rsplit_once('.'))
            .ok_or("invalid remote setting")?;
        let absolute;
        let value = if field == "url"
            && !value.is_empty()
            && !Path::new(value).is_absolute()
            && !value.contains(':')
        {
            absolute = source.join(value);
            absolute
                .to_str()
                .ok_or("remote checkout path is not UTF-8")?
        } else {
            value
        };
        if !matches!(field, "url" | "fetch") {
            return Err("invalid remote setting".into());
        }
        writeln!(
            config,
            "[remote {}]\n\t{field} = {}",
            quote(name),
            quote(value)
        )
        .map_err(|_| "cannot configure private remote")?;
    }
    Ok(())
}

/// Quote one Git config string without putting private config values in child argv.
fn quote(value: &str) -> String {
    let mut result = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => result.push_str("\\\\"),
            '"' => result.push_str("\\\""),
            '\n' => result.push_str("\\n"),
            '\t' => result.push_str("\\t"),
            '\x08' => result.push_str("\\b"),
            character => result.push(character),
        }
    }
    result.push('"');
    result
}

/// Run a bounded Git command without printing configuration or credentials.
fn git(repo: &Path, args: &[&str]) -> Result<Output> {
    let mut command = Command::new("git");
    command.current_dir(repo).args(args).stdin(Stdio::null());
    capture(&mut command, Duration::from_secs(20))
        .map_err(|_| "Git read could not start or finish".into())
}

/// Refuse an incomplete projection before any refresh can use it.
fn check(output: Output, operation: &str) -> Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(operation.into())
    }
}

/// Decode a single Git path or ref without exposing it in diagnostics.
fn line(output: &Output) -> Result<&str> {
    std::str::from_utf8(&output.stdout)
        .map(str::trim)
        .map_err(|_| "Git result is not UTF-8".into())
}

/// Resolve a configured input relative to the caller without changing the live path.
fn absolute(path: &Path) -> Result<PathBuf> {
    let expanded = path
        .strip_prefix("~")
        .ok()
        .and_then(|tail| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(tail)));
    std::path::absolute(expanded.as_deref().unwrap_or(path))
        .map_err(|_| "invalid Keeper repository path".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::git_test_support;

    #[test]
    fn preview_rejects_malformed_repository_entries_and_tolerates_absent_decisions() {
        let root = tempfile::tempdir().unwrap();
        let mut config = serde_json::json!({"repos": {"demo": 7}});
        assert_eq!(
            Repositories::new(root.path())
                .project(&mut config)
                .unwrap_err(),
            "invalid Keeper repository path"
        );
        let mut config = serde_json::json!({"decisions_file": root.path().join("absent/book.md")});
        Repositories::new(root.path()).project(&mut config).unwrap();
        assert_eq!(
            config["decisions_file"],
            root.path()
                .join("unavailable-decisions.md")
                .to_str()
                .unwrap()
        );
    }

    /// Exercise a fetch into an alternate-backed checkout while the source refs stay untouched.
    #[test]
    fn preview_fetch_only_updates_the_private_ref_store() {
        let root = tempfile::tempdir().unwrap();
        let upstream = root.path().join("remote");
        let source = root.path().join("source");
        let scratch = root.path().join("scratch");
        fs::create_dir(&upstream).unwrap();
        fs::create_dir(&scratch).unwrap();
        for args in [
            ["init", "-qb", "main"].as_slice(),
            &["commit", "--allow-empty", "-qm", "base"],
        ] {
            assert!(git_test_support::command(&upstream)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        check(
            git(root.path(), &["clone", "--quiet", "remote", "source"]).unwrap(),
            "clone source",
        )
        .unwrap();
        check(
            git(&source, &["branch", "lane/item"]).unwrap(),
            "create lane",
        )
        .unwrap();
        let before = git(&source, &["for-each-ref"]).unwrap().stdout;
        assert!(git_test_support::command(&upstream)
            .args(["commit", "--allow-empty", "-qm", "advance"])
            .status()
            .unwrap()
            .success());
        let dest = Repositories::new(&scratch)
            .checkout(&source, "demo")
            .unwrap();
        assert_eq!(git(&dest, &["for-each-ref"]).unwrap().stdout, before);
        check(
            git(&dest, &["fetch", "--quiet", "origin"]).unwrap(),
            "fetch privately",
        )
        .unwrap();
        assert_eq!(git(&source, &["for-each-ref"]).unwrap().stdout, before);
        assert_ne!(git(&dest, &["for-each-ref"]).unwrap().stdout, before);
        assert!(!source.join(".git/FETCH_HEAD").exists());
    }
}
