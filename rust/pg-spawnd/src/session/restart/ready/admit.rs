use super::super::{lifecycle::role_stopped, prompt};
use super::{card, evidence, revalidate, Check, Guard, Host, Machine, PeerProof};
use crate::session::paths::{var, Paths};
use std::{fs, io};

impl Guard {
    /// Recheck the local evidence and publish the staged prompt at the command boundary.
    pub(in crate::session) fn admit_local(
        &self,
        paths: &Paths,
        role: &str,
        seq: u64,
        supplied: &str,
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
        let (before, mut earlier) = guard.sample(&check, &rows()?)?;
        let sampled = rows()?;
        let (mut proof, activity) = guard.sample(&check, &sampled)?;
        let latest = rows()?;
        if !ready_name_available(paths, role, seq, &latest)
            .map_err(|error| format!("cannot reserve ready session name: {error}"))?
        {
            return Err(format!(
                "ready session name {role}-{seq:04} is already in use"
            ));
        }
        earlier.retain(|peer| !activity.iter().any(|new| new.id == peer.id));
        let activity = evidence::recheck_rows(
            &check,
            &guard,
            &proof,
            &sampled,
            &latest,
            activity.into_iter().chain(earlier),
        )?;
        proof.idle = activity.iter().map(|peer| peer.id.clone()).collect();
        for id in before.live {
            if !proof.live.contains(&id) {
                proof.live.push(id);
            }
        }
        guard.observe(&latest);
        proof.sessions = guard.observed;
        let receipt = self
            .receipt
            .as_deref()
            .ok_or("missing ready admission path")?;
        let wire = serde_json::to_string(&proof).map_err(|error| error.to_string())?;
        let saved = prompt::stage(receipt, &wire).map_err(|error| error.to_string())?;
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
                self.remove_receipt();
                Err(unwritable(error))
            }
        }
    }

    /// Clear the launch evidence only when no Claude process was created.
    pub(in crate::session) fn remove_receipt(&self) {
        if let Some(path) = &self.receipt {
            let _ = fs::remove_file(path);
        }
    }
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
