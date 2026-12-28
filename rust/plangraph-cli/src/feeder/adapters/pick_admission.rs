//! Recover a pick's admission from the local spawner lifecycle journal.
use super::*;
use crate::feeder::{
    picks::{OwnerPick, PickAdmission, Saved},
    receipts,
};
use pg_worker_core::run::{
    chain_record::{self, Admission, Pick, Receipt, Step},
    lifecycle::{native_handoff_released, native_supervisor_started},
    record::{is_terminal_status, run_dir, valid_run_id},
    record_file::{read_json, ReadError},
    review_signal::is_origin_copy,
};

impl<T: Transport> Adapters<'_, T> {
    /// Replay a saved answer only while the owner's exact epoch is still held in Keeper.
    pub(in crate::feeder) fn pick_holds_claim(
        &self,
        state: &Path,
        pick: &Saved,
        answer: &Value,
    ) -> Result<bool, String> {
        let Some(admission) = pick.answered_admission(state, answer)? else {
            return Ok(false);
        };
        self.admission_holds_claim(state, &admission)
    }

    /// Read the exact Keeper epoch even if maintenance stopped renewing it in review.
    pub(in crate::feeder) fn admission_holds_claim(
        &self,
        state: &Path,
        admission: &Receipt<Admission>,
    ) -> Result<bool, String> {
        let path = run_dir(state, &admission.common.writer_run_id)
            .map_err(|_| "pick admission unreadable")?
            .join("record.json");
        if !native_handoff_released(&path)
            && !read_json(&path).is_ok_and(|row| native_supervisor_started(&row))
        {
            return Ok(false);
        }
        let key = &admission.common.items[0].key;
        let current = self.keeper.call_before(
            &format!("show?fmt=json&key={key}"),
            None,
            crate::feeder::deadline::work_deadline(),
        )?;
        let until = current["lease_until"]
            .as_str()
            .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok());
        Ok(current["key"] == *key
            && current["claimed_by"] == admission.detail.claimant
            && current["epoch"].as_u64() == admission.detail.epochs.get(key).copied()
            && (current["state"] == "in_review"
                || current["state"] == "claimed"
                    && until.is_some_and(|until| until > chrono::Utc::now())))
    }

    /// Confirm a local reply against the local owner receipts.
    pub(in crate::feeder) fn local_pick_admission(
        &self,
        state: &Path,
        pick: &Saved,
        reply: &Value,
    ) -> Result<Option<PickAdmission>, String> {
        let Some(run) = reply["run_id"].as_str().filter(|id| valid_run_id(id)) else {
            return Err("pick run id invalid".into());
        };
        if is_origin_copy(reply) {
            return Ok(None);
        }
        let chain = chain_record::owned(state, run, false);
        if !chain.contains_key(Admission::FILE)
            && chain_record::read::<Admission>(state, run)
                .map_err(|_| "pick admission unreadable")?
                .is_some()
        {
            return Err("pick_admission_conflict".into());
        }
        let mut row = reply.clone();
        row["chain"] = Value::Object(chain);
        admission(&row, pick)
    }

    /// Scan the local journal before accepting a match, within the feeder deadline.
    pub(in crate::feeder) fn recover_pick(
        &self,
        state: &Path,
        pick: &Saved,
    ) -> Result<OwnerPick, String> {
        self.scan_pick(state, pick, true)
    }

    /// Inspect an in-flight dispatch without writing its scan checkpoint.
    pub(in crate::feeder) fn observe_pick(
        &self,
        state: &Path,
        pick: &Saved,
    ) -> Result<OwnerPick, String> {
        self.scan_pick(state, pick, false)
    }

    /// Verify the unique owner run across all available journal pages.
    fn scan_pick(&self, state: &Path, pick: &Saved, checkpoint: bool) -> Result<OwnerPick, String> {
        let cap = Instant::now() + Duration::from_secs(30);
        let end = source_deadline().map_or(cap, |hard| hard.min(cap));
        let mut scan = pick.owner_scan(&self.state)?;
        loop {
            let mut cmd = Command::new("pg-spawnd");
            cmd.envs(self.env)
                .env("PLANGRAPH_SPAWN_STATE", state)
                .args(["runs", "--changed-since"])
                .arg(scan.cursor.to_string());
            let page =
                output_before(&mut cmd, Some(end)).map_err(|_| "pick_admission_unavailable")?;
            let rows = page["rows"]
                .as_array()
                .ok_or("pick_admission_unavailable")?;
            for row in rows {
                if let Some(mut result) = admission(row, pick)? {
                    if let Some(old) = &scan.found {
                        if old.run != result.run || old.computer != result.computer {
                            return Err("pick_admission_conflict".into());
                        }
                        result.started |= old.started;
                    }
                    scan.found = Some(result);
                }
            }
            if Instant::now() >= end {
                return Err("pick_admission_unavailable".into());
            }
            if page["more"] == false {
                return if let Some(found) = scan.found {
                    Ok(OwnerPick::Found(found))
                } else if unpublished_claim(state, pick, end)?
                    || self.claim_unresolved(pick, end)?
                {
                    Ok(OwnerPick::Pending)
                } else {
                    Ok(OwnerPick::Missing)
                };
            }
            scan.cursor = page["next_cursor"]
                .as_u64()
                .filter(|next| *next > scan.cursor)
                .ok_or("pick_admission_unavailable")?;
            if checkpoint {
                pick.save_owner_scan(&self.state, &scan)?;
            }
        }
    }

    /// Check the owner's live item when the journal has no registration for this attempt.
    fn claim_unresolved(&self, pick: &Saved, end: Instant) -> Result<bool, String> {
        let key = pick.keys().next().ok_or("pick_admission_unavailable")?;
        let current = self
            .keeper
            .call_before(&format!("show?fmt=json&key={key}"), None, Some(end))
            .map_err(|_| "pick_admission_unavailable")?;
        if current["key"] != key || !current["state"].is_string() {
            return Err("pick_admission_unavailable".into());
        }
        if !matches!(current["state"].as_str(), Some("claimed" | "in_review")) {
            return Ok(false);
        }
        let holder = current["claimed_by"]
            .as_str()
            .ok_or("pick_admission_unavailable")?;
        let claiming =
            spawner_env(self.env, Some(end)).map_err(|_| "pick_admission_unavailable")?;
        let owner = (Keeper { env: &claiming })
            .call_before("whoami?fmt=json", None, Some(end))
            .map_err(|_| "pick_admission_unavailable")?;
        Ok(owner["name"].as_str().ok_or("pick_admission_unavailable")? == holder)
    }
}

/// A live admission or unresolved request can predate the first lifecycle row.
fn unpublished_claim(state: &Path, pick: &Saved, end: Instant) -> Result<bool, String> {
    let unavailable = "pick_admission_unavailable";
    let dirs = match fs::read_dir(state.join("runs")) {
        Ok(dirs) => dirs,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(unavailable.into()),
    };
    for dir in dirs {
        if Instant::now() >= end {
            return Err(unavailable.into());
        }
        let dir = dir.map_err(|_| unavailable)?;
        let name = dir.file_name();
        let Some(run) = name.to_str().filter(|run| valid_run_id(run)) else {
            continue;
        };
        match read_json(&dir.path().join("pending-batch-claim.json")) {
            Ok(row) if row["batch_id"] == pick.id() => return Ok(true),
            Ok(row) if row["batch_id"].is_string() => (),
            Err(ReadError::Missing) => (),
            _ => return Err(unavailable.into()),
        }
        let Some(admission) = chain_record::read::<Admission>(state, run)
            .map_err(|_| unavailable)?
            .filter(|row| row.common.batch_id == pick.id())
        else {
            continue;
        };
        if admission.common.state == "admitted"
            || (Some(run) != pick.receipt.detail.previous_unstarted_run.as_deref()
                && dir.path().join("record.json").exists()
                && chain_record::read::<Pick>(state, run)
                    .map_err(|_| unavailable)?
                    .is_some())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Bind both receipts and distinguish registration from a supervisor start.
fn admission(row: &Value, pick: &Saved) -> Result<Option<PickAdmission>, String> {
    let claim = &row["chain"][Admission::FILE];
    if claim["batch_id"] != pick.id() || is_origin_copy(row) {
        return Ok(None);
    }
    let run = row["run_id"].as_str().ok_or("pick_admission_conflict")?;
    let admission: Receipt<Admission> =
        serde_json::from_value(claim.clone()).map_err(|_| "pick_admission_conflict")?;
    if row["role"] != "implement"
        || claim.get("fetched_from").is_some()
        || !receipts::picked_admission(&pick.receipt, &pick.input.card, &admission, run)
    {
        return Err("pick_admission_conflict".into());
    }
    let supervisor_started = native_supervisor_started(row);
    if pick.receipt.detail.previous_unstarted_run.as_deref() == Some(run) {
        return if supervisor_started {
            Err("pick_admission_conflict".into())
        } else {
            Ok(None)
        };
    }
    let receipt = &row["chain"][Pick::FILE];
    if receipt.is_null() {
        return if supervisor_started {
            Err("pick_admission_conflict".into())
        } else {
            Ok(None)
        };
    }
    let observed: Receipt<Pick> =
        serde_json::from_value(receipt.clone()).map_err(|_| "pick_admission_conflict")?;
    if observed != pick.record_for_run(run) || receipt.get("fetched_from").is_some() {
        return Err("pick_admission_conflict".into());
    }
    let finished = admission.common.state == "released"
        && row["ended"].is_number()
        && row["status"].as_str().is_some_and(is_terminal_status);
    Ok(Some(PickAdmission {
        run: run.into(),
        computer: admission.detail.computer,
        started: supervisor_started,
        finished,
    }))
}
