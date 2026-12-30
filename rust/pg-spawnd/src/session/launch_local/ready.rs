//! Admit a direct ready launch and distinguish refusal from an uncertain start.

use super::super::{
    paths::Paths,
    policy::Admission,
    restart::ready::{PeerProof, REFUSED_LINE},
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
) -> Result<(Output, Option<PeerProof>), Failure> {
    let Some((guard, supplied)) = request
        .restart
        .as_ref()
        .and_then(|restart| restart.ready.as_ref())
    else {
        return command
            .output()
            .map(|output| (output, None))
            .map_err(|_| Failure::Spawn);
    };
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let proof = guard
        .admit_local(paths, &request.args.role, supplied)
        .map_err(Failure::Refused)?;
    let child = command.spawn().map_err(|_| {
        guard.remove_receipt();
        Failure::Spawn
    })?;
    let output = child.wait_with_output().map_err(Failure::Wait)?;
    Ok((output, Some(proof)))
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
