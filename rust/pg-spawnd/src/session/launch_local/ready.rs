//! Admit a direct ready launch and distinguish refusal from an uncertain start.

use super::super::{
    paths::Paths,
    policy::Admission,
    restart::{
        lifecycle::counter_of,
        ready::{ready_name_available, PeerProof, REFUSED_LINE},
    },
    storage, Request,
};
use crate::external_run::Registered;
use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

pub(super) enum Failure {
    Refused(String),
    Spawn,
    Wait(io::Error),
}

pub(super) fn reserve_seq(paths: &Paths, request: &Request) -> io::Result<u64> {
    let role = &request.args.role;
    let rows = super::super::agent_roster()?;
    let floor = rows
        .iter()
        .filter_map(|row| counter_of(row, role))
        .chain(request.spec["seq"].as_u64())
        .max()
        .unwrap_or(0);
    loop {
        let seq = storage::next_seq_after(&paths.state, floor)?;
        if ready_name_available(paths, role, seq, &rows)? {
            return Ok(seq);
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

pub(super) fn run(
    request: &Request,
    paths: &Paths,
    mut command: Command,
    seq: u64,
    launched_ms: u128,
) -> Result<(Output, Option<PeerProof>, u128), Failure> {
    let Some((guard, supplied)) = request
        .restart
        .as_ref()
        .and_then(|restart| restart.ready.as_ref())
    else {
        return command
            .output()
            .map(|output| (output, None, launched_ms))
            .map_err(|_| Failure::Spawn);
    };
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (proof, published) = guard
        .admit_local(paths, &request.args.role, seq, supplied)
        .map_err(Failure::Refused)?;
    let launched_ms = storage::epoch_millis();
    let child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            match published.restore() {
                Ok(()) => guard.remove_receipt(),
                Err(error) => eprintln!("fleet-launch: restart prompt rollback failed: {error}"),
            }
            return Err(Failure::Spawn);
        }
    };
    let output = child.wait_with_output().map_err(Failure::Wait)?;
    Ok((output, Some(proof), launched_ms))
}

pub(super) fn check_successor(
    request: &Request,
    proof: &PeerProof,
    id: &str,
) -> Result<(), Failure> {
    let (guard, _) = request
        .restart
        .as_ref()
        .and_then(|restart| restart.ready.as_ref())
        .expect("ready admission for guarded launch");
    if guard.already_live(id, proof) {
        return Err(Failure::Refused(format!(
            "launcher returned pre-existing session {id}"
        )));
    }
    Ok(())
}
