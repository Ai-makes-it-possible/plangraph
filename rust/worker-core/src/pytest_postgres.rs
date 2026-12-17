use crate::git::{check_rev, git_bytes, GitError};
use std::io::{self, Read};
use std::path::{Component, Path};

/// Classify a repository-relative test path and optional source for the keeper job.
fn selects(path: &Path, source: &str) -> bool {
    let mut components = path.components();
    if components.next() != Some(Component::Normal("tests".as_ref())) {
        return false;
    }
    let Some(Component::Normal(name)) = components.next() else {
        return false;
    };
    if name == "contract" {
        return true;
    }
    if components.next().is_some() {
        return false;
    }
    let Some(name) = name.to_str() else {
        return false;
    };
    const EXPLICIT: &[&str] = &[
        "test_projector_ddl.py",
        "test_worker_claim.py",
        "test_claim_parity_dispatch.py",
    ];
    EXPLICIT.contains(&name)
        || name
            .strip_prefix("test_keeper_")
            .and_then(|suffix| suffix.strip_suffix(".py"))
            .is_some_and(|stem| !stem.is_empty())
        || (supports_postgres(source)
            && [
                "keeper_util",
                "door_util",
                "plangraph.keeper",
                "from plangraph import",
            ]
            .iter()
            .any(|word| source.contains(word)))
}

/// Exclude SQLite-only sources from the Postgres fixture suite.
pub fn supports_postgres(source: &str) -> bool {
    !source.contains("sqlite3")
}

/// Select the Postgres suite from the requested Git tree.
pub fn inventory(root: &Path, head: &str) -> Result<Vec<String>, GitError> {
    check_rev(head)?;
    let entries = git_bytes(
        root,
        &["ls-tree", "-rz", "--name-only", head, "--", "tests"],
    )?;
    let entries = String::from_utf8_lossy(&entries);
    let mut paths = Vec::new();
    if root.join("tests/contract").is_dir()
        || entries
            .split_terminator('\0')
            .any(|path| path.starts_with("tests/contract/"))
    {
        paths.push("tests/contract".to_owned());
    }
    let top_level = entries.split_terminator('\0').filter(|path| {
        path.strip_prefix("tests/").is_some_and(|name| {
            name.starts_with("test_") && name.ends_with(".py") && !name.contains('/')
        })
    });
    for path in top_level {
        if selects(Path::new(path), "")
            || selects(
                Path::new(path),
                &String::from_utf8_lossy(&git_bytes(root, &["show", &format!("{head}:{path}")])?),
            )
        {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

/// Emit the classification as a JSON Boolean.
pub fn read_source(path: &str, mut input: impl Read) -> io::Result<bool> {
    let mut source = String::new();
    input.read_to_string(&mut source)?;
    Ok(selects(Path::new(path), &source))
}
