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
        || (!source.contains("sqlite3")
            && [
                "keeper_util",
                "door_util",
                "plangraph.keeper",
                "from plangraph import",
            ]
            .iter()
            .any(|word| source.contains(word)))
}

/// Emit the classification as a JSON Boolean.
pub(crate) fn run(path: &str) -> io::Result<bool> {
    let mut source = String::new();
    io::stdin().read_to_string(&mut source)?;
    Ok(selects(Path::new(path), &source))
}
