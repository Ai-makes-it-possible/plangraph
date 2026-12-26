//! The permission for live starts. The setting names one decision; its row of the protected
//! decision log must carry `Feeder-Live: <host id> <full commit id>` for this computer, and the
//! installed release must be that commit or a later one on main. Anything else holds the tick.

use super::adapters::{module_path, output_within};
use super::deadline::source_deadline;
use super::{canonical_host, Env, Policy};
use crate::deploy_manifest::stamp::{object_id, ReleaseReceipt};
use crate::host_sync::release;
use serde_json::{json, Value};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// The hidden `plangraph feed` verb that reads one row in its own process, under a time limit.
pub(super) const VERB: &str = "decision-row";
/// The configured decision log, the same one the spawner's waivers are read from.
const LOG: &str = "PLANGRAPH_BASE_DECISIONS_FILE";
const TOKEN: &str = "Feeder-Live: ";
const READ_CAP: Duration = Duration::from_secs(20);
const GIT_CAP: Duration = Duration::from_secs(10);

/// A configured value of the environment that is not blank.
fn set<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

/// Read one row through the Keeper's reader, whose Python bridge exists on Unix only.
#[cfg(unix)]
fn read_row(env: &Env, log: &str, id: &str) -> Value {
    let python = set(env, "PLANGRAPH_PYTHON")
        .or_else(|| set(env, "PG_KEEPER_PYTHON"))
        .map(PathBuf::from);
    crate::keeper_policy::refresh_preview::decision_row::read(python, Path::new(log), id)
}

/// No writer host without the bridge can be permitted.
#[cfg(not(unix))]
fn read_row(_: &Env, _: &str, _: &str) -> Value {
    json!({"held":"decision_unreadable"})
}

/// Print what the row of `id` decides; the parent command reads this one line.
pub(super) fn print_row(env: &Env, id: &str) -> i32 {
    let row = match set(env, LOG) {
        None => configured_row(env, id),
        Some(log) => read_row(env, log, id),
    };
    println!("{row}");
    0
}

/// Read the authority from the configured ledger when a log file was not supplied.
fn configured_row(env: &Env, id: &str) -> Value {
    use crate::decision_ledger::{self, Source};
    let home = decision_ledger::home(env);
    let result = decision_ledger::source(&home, env).and_then(|source| match source {
        Source::Log => Ok(None),
        Source::Keeper => decision_ledger::read_document(&home, env).map(Some),
    });
    match result {
        Ok(None) => json!({"held":"decision_log_unconfigured"}),
        #[cfg(unix)]
        Ok(Some(text)) => {
            let python = set(env, "PLANGRAPH_PYTHON")
                .or_else(|| set(env, "PG_KEEPER_PYTHON"))
                .map(PathBuf::from);
            crate::keeper_policy::refresh_preview::decision_row::read_text(python, &text, id)
        }
        #[cfg(not(unix))]
        Ok(Some(_)) => json!({"held":"decision_unreadable"}),
        Err(reason) => {
            eprintln!("feeder grant: {reason}");
            json!({"held":"decision_unreadable"})
        }
    }
}

/// Read the decision cell in a child, optionally using the feeder's trusted checkout modules.
pub(super) fn cell(
    env: &Env,
    id: &str,
    module_path: Option<std::ffi::OsString>,
) -> Result<String, String> {
    let unreadable = |_| "decision_unreadable".to_owned();
    let binary = std::env::current_exe().map_err(|_| "decision_unreadable".to_owned())?;
    let mut command = Command::new(binary);
    command.args(["feed", VERB, id]).envs(env);
    if let Some(path) = module_path {
        command.env("PYTHONPATH", path);
    }
    let row = output_within(command, READ_CAP).map_err(unreadable)?;
    match (row["cell"].as_str(), row["held"].as_str()) {
        (Some(cell), None) => Ok(cell.into()),
        (_, Some(held)) => Err(held.into()),
        _ => Err("decision_unreadable".into()),
    }
}

/// The host and commit of the one grant token of a decision cell.
fn token(cell: &str) -> Result<(&str, &str), &'static str> {
    let mut grants = cell.match_indices(TOKEN).filter_map(|(at, _)| {
        let inside_a_word = cell[..at].ends_with(|c: char| c.is_alphanumeric() || "-_".contains(c));
        let (host, rest) = cell[at + TOKEN.len()..].split_once(' ')?;
        let commit = rest.get(..40)?;
        let whole = !rest[40..].starts_with(|c: char| c.is_ascii_alphanumeric());
        let named = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
        (!inside_a_word && named && whole && object_id(commit)).then_some((host, commit))
    });
    match (grants.next(), grants.next()) {
        (Some(grant), None) => Ok(grant),
        (None, _) => Err("decision_grants_no_start"),
        _ => Err("decision_grants_more_than_once"),
    }
}

/// The commit of the release installed here: a receipt whose binaries are the installed ones.
fn installed_release(home: &Path) -> Option<String> {
    let state = release::state_path(home);
    [false, true].into_iter().find_map(|keeper| {
        let receipt = ReleaseReceipt::read(&release::stamp_path(&state, keeper)).ok()?;
        let head = receipt.activated_head();
        let installed = receipt.schema == 2
            && object_id(head)
            && receipt.binaries.contains_key("plangraph")
            && release::verify_installed(&release::binary_dir(home), &receipt).is_ok();
        installed.then(|| head.to_owned())
    })
}

/// Whether `later` of the checkout holds `commit`; an unknown commit is not held.
fn holds(repo: &Path, later: &str, commit: &str) -> bool {
    let mut git = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut git);
    git.current_dir(repo)
        .args(["merge-base", "--is-ancestor", commit, later]);
    pg_worker_core::host_command::capture_before(&mut git, GIT_CAP, source_deadline())
        .is_ok_and(|output| output.status.success())
}

/// Whether decision `id` permits `computer` to start writers with the installed release; the
/// error names what is missing and goes into the decision record.
pub(super) fn check(
    env: &Env,
    home: &Path,
    repo: &Path,
    id: &str,
    computer: &str,
    names: &Policy,
) -> Result<(), String> {
    if set(env, LOG).is_none()
        && crate::decision_ledger::source(home, env).map_err(|_| "decision_unreadable")?
            == crate::decision_ledger::Source::Log
    {
        return Err("decision_log_unconfigured".into());
    }
    let cell = cell(env, id, module_path(env, repo))?;
    let (host, commit) = token(&cell)?;
    if canonical_host(host, names) != computer {
        return Err("decision_names_another_host".into());
    }
    let installed = installed_release(home).ok_or("installed_release_unknown")?;
    if !holds(repo, &installed, commit) {
        return Err("granted_commit_not_in_release".into());
    }
    if !holds(repo, "refs/remotes/origin/main", &installed) {
        return Err("installed_release_not_on_main".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the exact form grants, and only once in a cell.
    #[test]
    fn a_grant_token_is_read_only_in_its_exact_form() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let granted = format!("Feeder-Live: fixture-host {commit}");
        for cell in [
            granted.clone(),
            format!("Live. `{granted}`."),
            format!("Write Feeder-Live: <host id> <full commit id>. {granted}"),
        ] {
            assert_eq!(token(&cell), Ok(("fixture-host", commit)), "{cell}");
        }
        for cell in [
            format!("X-{granted}"),
            format!("Feeder-Live:fixture-host {commit}"),
            format!("Feeder-Live: fixture-host  {commit}"),
            format!("{granted}8"),
            format!("Feeder-Live: fixture-host {}", &commit[..39]),
            format!("Feeder-Live: fixture-host {}", commit.to_ascii_uppercase()),
        ] {
            assert_eq!(token(&cell), Err("decision_grants_no_start"), "{cell}");
        }
        assert_eq!(
            token(&format!("{granted} and {granted}")),
            Err("decision_grants_more_than_once")
        );
    }
}
