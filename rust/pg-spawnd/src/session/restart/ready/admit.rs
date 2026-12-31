use super::super::{lifecycle::role_stopped, prompt};
use super::{card, evidence, observe, revalidate, Check, Guard, Host, Machine, PeerProof};
use crate::session::paths::{var, Paths};
use serde_json::Value;
use std::{fs, io, time::UNIX_EPOCH};

impl Guard {
    /// Recheck the local evidence and publish the staged prompt at the command boundary.
    pub(in crate::session) fn admit_local(
        &self,
        paths: &Paths,
        role: &str,
        seq: u64,
        supplied: &str,
        reserved: &[Value],
    ) -> Result<(PeerProof, prompt::Published), String> {
        let restart = prompt::restart_path(&paths.state, role);
        let unwritable = |error: io::Error| format!("restart record unwritable: {error}");
        let staged = prompt::stage(&restart, supplied).map_err(unwritable)?;
        staged.as_file().sync_all().map_err(unwritable)?;
        let previous = prompt::Previous::save(restart).map_err(unwritable)?;
        let host = Machine::new(paths.state.clone(), &paths.home);
        let local = var("FLEET_LOCAL_HOST").unwrap_or_else(crate::session::local_hostname);
        let check = Check {
            host: &host,
            state: &paths.state,
            config: &host.config,
            attendance: &card::attendance_dir(&paths.home),
            local: &local,
            role,
        };
        let rows = || {
            host.roster()
                .map_err(|e| format!("agents roster unreadable: {e}"))
        };
        let mut guard = self.clone();
        observe(&mut guard.observed, reserved);
        let before = guard.check(&check, &rows()?)?;
        let sampled = rows()?;
        let mut proof = guard.check(&check, &sampled)?;
        let latest = rows()?;
        if !ready_name_available(paths, role, seq, &latest)
            .map_err(|error| format!("cannot reserve ready session name: {error}"))?
        {
            return Err(format!(
                "ready session name {role}-{seq:04} is already in use"
            ));
        }
        let activity = evidence::recheck_rows(&check, &guard, &proof, &sampled, &latest)?;
        proof.idle = activity.iter().map(|peer| peer.id.clone()).collect();
        proof.peers.extend(
            activity
                .iter()
                .map(|peer| (peer.id.clone(), peer.process.clone())),
        );
        for id in before.live {
            if !proof.live.contains(&id) {
                proof.live.push(id);
            }
        }
        observe(&mut guard.observed, &latest);
        proof.sessions = guard.observed;
        proof.may_have_started = true;
        let receipt = self
            .receipt
            .as_deref()
            .ok_or("missing ready admission path")?;
        let saved = stage_proof(receipt, &proof).map_err(|error| error.to_string())?;
        // Use a filesystem timestamp for job-file diagnostics. Roster identity still
        // uses the stricter wall clock sampled at spawn.
        proof.diagnostic_floor_ms = saved
            .as_file()
            .metadata()
            .ok()
            .and_then(|info| info.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|age| age.as_millis());
        revalidate(&check, &activity)?;
        if role_stopped(&paths.state, role) {
            return Err("role deliberately stopped".into());
        }
        saved
            .persist(receipt)
            .map_err(|error| error.error.to_string())?;
        match previous.publish(staged) {
            Ok(published) => Ok((proof, published)),
            Err(error) => {
                let _ = self.no_spawn(&mut proof);
                Err(unwritable(error))
            }
        }
    }

    /// Record the reservation sample even when later setup fails before admission.
    pub(in crate::session) fn record_reservation(&self, rows: &[Value]) -> io::Result<()> {
        let mut proof = PeerProof {
            sessions: self.observed.clone(),
            peers: self.peers.clone(),
            ..PeerProof::default()
        };
        observe(&mut proof.sessions, rows);
        self.write_proof(&proof)
    }

    /// Establish whether the launch command returned an ordinary failure without accepting a job.
    pub(in crate::session) fn record_exit(
        &self,
        proof: &mut PeerProof,
        acknowledged: bool,
        code: Option<i32>,
    ) -> io::Result<()> {
        proof.acknowledged = acknowledged;
        proof.failed_without_ack = !acknowledged && code.is_some_and(|code| code != 0);
        self.write_proof(proof)
    }

    /// Keep observations when the launch did not start and the staged pair can be released.
    pub(in crate::session) fn no_spawn(&self, proof: &mut PeerProof) -> io::Result<()> {
        proof.may_have_started = false;
        self.write_proof(proof)
    }

    /// Replace a prior sample atomically so the parent sees a complete receipt.
    fn write_proof(&self, proof: &PeerProof) -> io::Result<()> {
        let receipt = self
            .receipt
            .as_deref()
            .ok_or_else(|| io::Error::other("missing admission path"))?;
        stage_proof(receipt, proof)?
            .persist(receipt)
            .map_err(|error| error.error)?;
        Ok(())
    }
}

/// Stage admission data in the private directory without exposing a partial receipt.
fn stage_proof(
    receipt: &std::path::Path,
    proof: &PeerProof,
) -> io::Result<tempfile::NamedTempFile> {
    prompt::stage(receipt, &serde_json::to_string(proof)?)
}

/// A direct ready start may only use a local number unclaimed by roster or launch records.
pub(in crate::session) fn ready_name_available(
    paths: &Paths,
    role: &str,
    seq: u64,
    rows: &[serde_json::Value],
) -> io::Result<bool> {
    use super::super::lifecycle::counter_of;
    if rows.iter().any(|row| counter_of(row, role) == Some(seq)) {
        return Ok(false);
    }
    let name = format!("{role}-{seq:04}");
    match fs::symlink_metadata(paths.session_spec(&name)) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let canonical = paths.state.join("launch").join(format!("{role}.json"));
    for record in [&canonical, &canonical.with_extension("pending.json")] {
        match crate::record_file::read_json(record) {
            Ok(spec) if spec["session_name"] == name || spec["seq"].as_u64() == Some(seq) => {
                return Ok(false);
            }
            Ok(_) | Err(crate::record_file::ReadError::Missing) => {}
            Err(crate::record_file::ReadError::Invalid) => {
                return Err(io::Error::other("unreadable local launch record"));
            }
        }
    }
    Ok(true)
}
