//! Failed health cycles and operator overrides in the shared rollout store.
use super::{cycle_lock, Config};
use crate::atomic;
use pg_worker_core::redact::redact;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub(super) const SCHEMA_HOLD: &str = "held for Keeper schema change";
const GENERATION: &str = "pending generation: ";

/// Report the owning host's publication marker alongside its verified artifacts.
pub(in crate::host_sync::release) fn observed_activation(
    repo: &Path,
    home: &Path,
    revision: &str,
) -> Option<serde_json::Value> {
    let config = super::cli::configured_rollout(home).ok()?;
    config.validate().ok()?;
    if config.repo.canonicalize().ok()? != repo.canonicalize().ok()? {
        return None;
    }
    let marker = config
        .shared_dir()
        .join(format!("{revision}.{}.good", config.host));
    atomic::regular(&marker).ok()?;
    let file = fs::File::open(marker).ok()?;
    let published = super::super::restart_plan::modified_ms(&file).ok()?;
    let mut contents = String::new();
    file.take(65).read_to_string(&mut contents).ok()?;
    (contents == revision && published > 0).then(|| {
        serde_json::json!({
            "repository": config.github_repo,
            "computer": config.host,
            "published_at_ms": published,
        })
    })
}

/// Record a failure under the fleet lock, returning whether this head is now fenced.
pub(super) fn record_failure(
    shared: &Path,
    sha: &str,
    error: &str,
    unit_base: Option<&str>,
) -> Result<(bool, Option<String>), String> {
    let pending = shared.join(format!("{sha}.pending"));
    let mut error = redact(error);
    if let Some(base) = unit_base {
        error.push_str(&format!("\n{}{base}", super::RECEIPTED_BASE_PREFIX));
    }
    let mut generation = None;
    let (path, reason, fenced) = match read_marker(&pending)? {
        Some(first) => (
            shared.join(format!("{sha}.bad")),
            format!("first cycle: {first}\nsecond cycle: {error}"),
            true,
        ),
        None => {
            if unit_base.is_some() {
                let mut random = [0; 16];
                match getrandom::fill(&mut random) {
                    Ok(()) => {
                        let id = format!("{:032x}", u128::from_be_bytes(random));
                        error.push_str(&format!("\n{GENERATION}{id}"));
                        generation = Some(id);
                    }
                    Err(error) => eprintln!("WARN host-sync pending generation: {error}"),
                }
            }
            (pending, error, false)
        }
    };
    atomic::write(&path, reason.as_bytes()).map_err(|error| error.to_string())?;
    Ok((fenced, generation))
}

/// Read a current generation only if exactly one correctly formed row is present.
pub(super) fn pending_generation(shared: &Path, sha: &str) -> Result<Option<String>, String> {
    let Some(marker) = read_marker(&shared.join(format!("{sha}.pending")))? else {
        return Ok(None);
    };
    let mut rows = marker
        .lines()
        .filter(|line| line.starts_with("pending generation"));
    let valid = rows
        .next()
        .and_then(|line| line.strip_prefix(GENERATION))
        .filter(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
    Ok(valid.filter(|_| rows.next().is_none()).map(str::to_owned))
}

/// Retire a pending failure after a healthy activation or after publishing a fence.
pub(super) fn clear_pending(shared: &Path, sha: &str) -> Result<(), String> {
    remove_marker(&shared.join(format!("{sha}.pending")))
}

/// Clear the requested health markers after recording the operator's reason under the fleet lock.
pub(super) fn clear(config: &Config, repo: &Path, sha: &str, reason: &str) -> Result<(), String> {
    config.validate()?;
    let configured = config.repo.canonicalize().map_err(|e| e.to_string())?;
    if repo.canonicalize().map_err(|e| e.to_string())? != configured {
        return Err("REPO does not match the configured rollout checkout".into());
    }
    let shared = config.shared()?;
    if !shared.is_dir() {
        return Err("the repository has no shared rollout state".into());
    }
    let Some(_fleet) = cycle_lock(&shared.join("rollout"))? else {
        return Err("another fleet rollout is running".into());
    };
    let mut markers = Vec::new();
    for suffix in ["pending", "bad"] {
        let path = shared.join(format!("{sha}.{suffix}"));
        if read_marker(&path)?.is_some_and(|value| value != SCHEMA_HOLD) {
            markers.push(suffix);
        }
    }
    if markers.is_empty() {
        return Err("the head has no bad or pending health marker".into());
    }
    let now = chrono::Utc::now();
    let audit = serde_json::json!({
        "head": sha,
        "host": config.host,
        "requested_at": now.to_rfc3339(),
        "reason": redact(reason),
        "markers": markers,
    });
    let audit_path = shared.join(format!(
        "{sha}.clear-{}.json",
        now.format("%Y%m%dT%H%M%S%.9fZ")
    ));
    atomic::write(&audit_path, audit.to_string().as_bytes()).map_err(|e| e.to_string())?;
    for suffix in markers {
        remove_marker(&shared.join(format!("{sha}.{suffix}")))?;
    }
    Ok(())
}

/// Read a marker without accepting links or treating a store error as absence.
fn read_marker(path: &Path) -> Result<Option<String>, String> {
    atomic::regular(path).map_err(|e| e.to_string())?;
    match fs::read_to_string(path) {
        Ok(marker) => Ok(Some(marker)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Remove a marker, accepting prior removal when recovering an interrupted activation.
fn remove_marker(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Select the newest earlier receipted revision on the candidate's first-parent history.
pub(super) fn last_good_receipt(
    repo: &Path,
    shared: &Path,
    host: &str,
    candidate: &str,
) -> Result<Option<String>, String> {
    let entries = match fs::read_dir(shared) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let suffix = format!(".{host}.good");
    let mut valid = std::collections::BTreeSet::new();
    for entry in entries {
        let name = entry.map_err(|error| error.to_string())?.file_name();
        let Some(sha) = name
            .to_str()
            .and_then(|name| name.strip_suffix(&suffix))
            .filter(|sha| super::super::object_id(sha))
        else {
            continue;
        };
        if sha != candidate && super::receipt(shared, sha, host)? {
            valid.insert(sha.to_owned());
        }
    }
    if valid.is_empty() {
        return Ok(None);
    }
    let history = super::git(repo, &["rev-list", "--first-parent", candidate])
        .map_err(|error| error.to_string())?;
    Ok(history
        .lines()
        .find(|sha| valid.contains(*sha))
        .map(str::to_owned))
}
