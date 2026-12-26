//! Execute a persisted claim and record which child received the findings argv.

use super::{
    claim_dir, claim_lock, read_claim_sidecar, record_claim, valid_claim, ChildExit, Claim,
    ClaimSidecar, LaunchError,
};
use crate::agent::resume_cmd;
use crate::contract::{lane_head, read_findings_pair};
use crate::record::{load_all_checked, write_durable, Record};
use crate::resume::policy::worktree;
use crate::system::{read_identity, System};
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// Load the one stopped launch that actually owns this claim.
fn claimed(state: &Path, id: &str) -> Result<(Record, Claim), LaunchError> {
    let mut matches = load_all_checked(&state.join("launch/sessions"))
        .map_err(|_| "launch-records-unreadable")?
        .into_iter()
        .filter_map(|rec| record_claim(&rec).map(|claim| (rec, claim)))
        .filter(|(_, claim)| claim.id == id);
    let (rec, claim) = matches.next().ok_or("no-launch-claim")?;
    if matches.next().is_some()
        || !rec.stopped()
        || rec.resume().is_some_and(|resume| {
            !resume["claim"]["failed_at"].is_null() || !resume["claim"]["failure"].is_null()
        })
        || rec.lane().as_deref() != Some(&claim.lane)
        || rec.resume_str("head") != Some(&claim.head)
        || rec
            .str("cwd")
            .and_then(|cwd| fs::canonicalize(cwd).ok())
            .as_ref()
            != Some(&claim.cwd)
        || rec.resume_round() >= claim.round
        || rec.handle().is_none()
    {
        return Err("invalid-launch-claim");
    }
    Ok((rec, claim))
}

/// Persist the wrapper's receipt privately and sync the directory entry.
fn save(path: &Path, sidecar: &ClaimSidecar) -> Result<(), LaunchError> {
    let json = serde_json::to_vec(sidecar).map_err(|_| "claim-sidecar-write")?;
    write_durable(path, &json).map_err(|_| "claim-sidecar-write")
}

/// Sync the ambiguous-exec state before invoking the operation that can deliver the prompt.
fn dispatch<T>(
    path: &Path,
    sidecar: &mut ClaimSidecar,
    start: impl FnOnce() -> T,
) -> Result<T, LaunchError> {
    sidecar.exec_pending = Some(true);
    save(path, sidecar)?;
    Ok(start())
}

/// Write a definite pre-exec failure while still holding the claim lock.
fn failure(path: &Path, mut sidecar: ClaimSidecar, why: LaunchError) -> Result<(), LaunchError> {
    sidecar.failure = Some(why.to_owned());
    save(path, &sidecar)?;
    Err(why)
}

/// Read the exact pair and confirm the lane still names the claim's reviewed head.
fn prompt(pr_dir: &Path, claim: &Claim) -> Result<String, LaunchError> {
    if lane_head(pr_dir, &claim.lane)? != claim.head {
        return Err("head-superseded");
    }
    read_findings_pair(pr_dir, &claim.lane, claim.round, &claim.head)?.ok_or("no-findings-pair")
}

/// Read a nanosecond wall-clock boundary immediately before exec.
fn launch_time() -> Option<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos(),
    )
    .ok()
    .filter(|ns| *ns > 0)
}

/// Start a claim once and retain the owner lock until the child's final status is recorded.
pub fn launch(state: &Path, pr_dir: &Path, id: &str) -> Result<(), LaunchError> {
    if !valid_claim(id) || std::env::var("PG_RESUME_CLAIM").as_deref() != Ok(id) {
        return Err("invalid-claim");
    }
    let _lock = claim_lock(state, id)?;
    if read_claim_sidecar(state, id)?.is_some() {
        return Err("claim-already-owned");
    }
    // Settlement can retire an unstarted claim while holding this lock.
    let (rec, claim) = claimed(state, id)?;
    let cwd = std::env::current_dir().map_err(|_| "claim-cwd-unreadable")?;
    if cwd != claim.cwd {
        return Err("claim-cwd-mismatch");
    }
    let dir = claim_dir(state);
    let proc_root = Path::new("/proc");
    let wrapper =
        read_identity(proc_root, std::process::id()).ok_or("wrapper-identity-unreadable")?;
    let path = dir.join(format!("{id}.json"));
    let mut sidecar = ClaimSidecar {
        claim: id.to_owned(),
        lane: claim.lane.clone(),
        head: claim.head.clone(),
        round: claim.round,
        cwd,
        offset: claim.offset,
        wrapper,
        spawned: false,
        exec_pending: Some(false),
        child: None,
        launched_at: None,
        launched_ns: None,
        exit: None,
        failure: None,
        prompt: None,
    };
    save(&path, &sidecar)?;
    let host = System {
        proc_root: proc_root.to_path_buf(),
        exit_wait_ms: 0,
        log_file: state.join("session-lifecycle.log"),
        log_failed: false,
    };
    if let Err(why) = worktree(&host, &rec, &claim.head) {
        return failure(&path, sidecar, why);
    }
    let prompt = match prompt(pr_dir, &claim) {
        Ok(prompt) => prompt,
        Err(why) => return failure(&path, sidecar, why),
    };
    let argv = match resume_cmd(&rec, &prompt) {
        Ok(argv) => argv,
        Err(why) => return failure(&path, sidecar, why),
    };
    let started = dispatch(&path, &mut sidecar, || {
        let launched_ns = launch_time().ok_or("launch-clock-unavailable")?;
        Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|child| (launched_ns, child))
            .map_err(|error| {
                eprintln!("pg-session-resume: agent exec: {error}");
                "agent-exec-failed"
            })
    })?;
    let (launched_ns, mut child) = match started {
        Ok(child) => child,
        Err(why) => return failure(&path, sidecar, why),
    };
    // The unreaped child keeps its PID even when the executable exits immediately.
    let Some(identity) = read_identity(proc_root, child.id()) else {
        let _ = child.wait();
        return Err("child-identity-unreadable");
    };
    sidecar.child = Some(identity);
    sidecar.spawned = true;
    sidecar.launched_at = Some(launched_ns / 1_000_000_000);
    sidecar.launched_ns = Some(launched_ns);
    sidecar.prompt = Some(prompt);
    let published = save(&path, &sidecar);
    let exit = child.wait().map_err(|_| "child-wait-failed")?;
    sidecar.exit = Some(ChildExit {
        code: exit.code(),
        signal: exit.signal(),
    });
    if let Err(why) = published {
        eprintln!("pg-session-resume: {why}");
    }
    save(&path, &sidecar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The persisted phase at the dispatch boundary is independent of child scheduling.
    #[test]
    fn dispatch_publishes_possible_exec_before_starting_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        fs::create_dir_all(claim_dir(state)).unwrap();
        let id = "fixture-claim";
        let path = claim_dir(state).join(format!("{id}.json"));
        let mut sidecar: ClaimSidecar = serde_json::from_value(json!({
            "claim":id, "lane":"lane-a", "head":"a".repeat(40), "round":1, "cwd":state,
            "offset":0, "wrapper":{"pid":90,"start":11}, "spawned":false, "exec_pending":false
        }))
        .unwrap();
        save(&path, &sidecar).unwrap();
        dispatch(&path, &mut sidecar, || {
            let before_exec = read_claim_sidecar(state, id).unwrap().unwrap();
            assert_eq!(before_exec.exec_pending, Some(true));
            assert!(!before_exec.spawned);
            assert!(before_exec.child.is_none());
        })
        .unwrap();
    }
}
