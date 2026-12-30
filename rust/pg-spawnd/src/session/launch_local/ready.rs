//! Admit a direct ready launch and distinguish refusal from an uncertain start.

use super::super::{
    identity,
    paths::{normalize, Paths},
    policy::Admission,
    restart::{
        lifecycle::counter_of,
        ready::{ready_name_available, PeerProof, REFUSED_LINE},
    },
    storage, Request,
};
use crate::external_run::Registered;
use serde_json::Value;
use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

const DIGEST_BINDING: &str = "PLANGRAPH_READY_DIGEST";

pub(super) enum Failure {
    Refused(String),
    Spawn,
    Wait(io::Error),
}

/// Reserve the next unused local number and retain the roster searched for collisions.
pub(super) fn reserve_seq(paths: &Paths, request: &Request) -> io::Result<(u64, Vec<Value>)> {
    let role = &request.args.role;
    let rows = super::super::agent_roster()?;
    let (guard, _) = request.ready().expect("ready name reservation");
    guard.record_reservation(&rows)?;
    let floor = rows
        .iter()
        .filter_map(|row| counter_of(row, role))
        .chain(request.spec["seq"].as_u64())
        .max()
        .unwrap_or(0);
    loop {
        let seq = storage::next_seq_after(&paths.state, floor)?;
        if ready_name_available(paths, role, seq, &rows)? {
            return Ok((seq, rows));
        }
    }
}

impl Failure {
    pub(super) fn report(
        self,
        run: Registered,
        admission: &Admission,
        name: &str,
        out: &mut dyn Write,
    ) -> io::Result<i32> {
        let (outcome, code, reason) = match self {
            Self::Refused(reason) => {
                writeln!(out, "{REFUSED_LINE}{reason}")?;
                ("refused", 2, reason)
            }
            Self::Spawn => {
                eprintln!("fleet-launch: launch executable unavailable");
                ("failed", 127, "launch_unavailable".into())
            }
            Self::Wait(error) => {
                eprintln!("fleet-launch: launch result unavailable: {error}");
                ("failed", 2, "launch_result_unavailable".into())
            }
        };
        run.finish("failed", code, Some(&reason))?;
        storage::record_outcome(admission, outcome, Some(name));
        Ok(2)
    }
}

/// Run the prepared command, with the last local admission for direct ready.
pub(super) fn run(
    request: &Request,
    paths: &Paths,
    mut command: Command,
    seq: u64,
    reserved: &[Value],
    launched_ms: u128,
) -> Result<(Output, Option<PeerProof>, u128), Failure> {
    command.env_remove("PLANGRAPH_READY_DIGEST_FILE");
    let Some((guard, supplied)) = request.ready() else {
        return command
            .env_remove(DIGEST_BINDING)
            .output()
            .map(|output| (output, None, launched_ms))
            .map_err(|_| Failure::Spawn);
    };
    let card = &request.restart.as_ref().expect("verified ready pair").card;
    let digest = serde_json::json!([request.args.role, guard.predecessor(), card]);
    command.env(DIGEST_BINDING, digest.to_string());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut proof, published) = guard
        .admit_local(paths, &request.args.role, seq, supplied, reserved)
        .map_err(Failure::Refused)?;
    let launched_ms = storage::epoch_millis();
    let child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            match published.restore() {
                Ok(()) => {
                    if let Err(error) = guard.no_spawn(&mut proof) {
                        eprintln!("fleet-launch: could not record prelaunch failure: {error}");
                    }
                }
                Err(error) => eprintln!("fleet-launch: restart prompt rollback failed: {error}"),
            }
            return Err(Failure::Spawn);
        }
    };
    let output = child.wait_with_output().map_err(Failure::Wait)?;
    let acknowledged =
        identity::ready_acknowledged(&normalize(&String::from_utf8_lossy(&output.stdout)));
    guard
        .record_exit(&mut proof, acknowledged, output.status.code())
        .map_err(|error| {
            Failure::Refused(format!("launch may still be running, no retry: {error}"))
        })?;
    Ok((output, Some(proof), launched_ms))
}

pub(super) fn check_successor(
    request: &Request,
    proof: &PeerProof,
    id: &str,
) -> Result<(), Failure> {
    let (guard, _) = request.ready().expect("ready admission for guarded launch");
    if guard.already_live(id, proof) {
        return Err(Failure::Refused(format!(
            "launcher returned pre-existing session {id}"
        )));
    }
    Ok(())
}
