//! Recover a pick's admission from the existing run-owner lifecycle feed.
use super::*;
use crate::feeder::{
    picks::{PickAdmission, Saved},
    receipts,
};
use pg_worker_core::run::{
    chain_record::{self, Admission, Pick, Receipt, Step},
    record::valid_run_id,
    review_signal::is_origin_copy,
};
use std::collections::BTreeMap;

impl<T: Transport> Adapters<'_, T> {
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
        let Some(admission) =
            chain_record::read::<Admission>(state, run).map_err(|_| "pick admission unreadable")?
        else {
            return Ok(None);
        };
        if !chain_record::owned(state, run, false).contains_key(Admission::FILE)
            || !receipts::picked_admission(&pick.receipt, &pick.input.card, &admission, run)
        {
            return Err("pick_admission_conflict".into());
        }
        Ok(Some(PickAdmission {
            local: true,
            run: run.into(),
            computer: admission.detail.computer,
            has_pick: false,
        }))
    }

    /// Page every configured owner, including owners other than the host that sent the request.
    pub(in crate::feeder) fn recover_pick(
        &self,
        pick: &Saved,
    ) -> Result<Option<PickAdmission>, String> {
        let end = Instant::now() + Duration::from_secs(30);
        let mut cursor = pick.cursor(&self.state)?;
        let mut found = BTreeMap::new();
        loop {
            let mut cmd = python(self.env, &self.repo);
            cmd.args(["-m", "plangraph.spawner.cli", "runs", "--changed-since"])
                .arg(cursor.to_string());
            let page =
                output_before(&mut cmd, Some(end)).map_err(|_| "pick_admission_unavailable")?;
            let hosts = page["hosts"]
                .as_object()
                .ok_or("pick_admission_unavailable")?;
            let local = std::iter::once((true, &page["local"]));
            for (local, host) in local.chain(hosts.values().map(|page| (false, page))) {
                for row in host["rows"].as_array().into_iter().flatten() {
                    if let Some(result) = admission(row, pick, local)? {
                        found.insert(result.run.clone(), result);
                    }
                }
            }
            if found.len() > 1 {
                return Err("pick_admission_conflict".into());
            }
            if let Some((_, run)) = found.pop_first() {
                return Ok(Some(run));
            }
            if !std::iter::once(&page["local"])
                .chain(hosts.values())
                .any(|page| page["more"] == true)
            {
                return if hosts.values().any(|page| page.get("error").is_some()) {
                    Err("pick_admission_unavailable".into())
                } else {
                    Ok(None)
                };
            }
            let next = &page["next_cursor"];
            if !next.is_object() || next == &cursor {
                return Err("pick_admission_unavailable".into());
            }
            pick.save_cursor(&self.state, next)?;
            cursor = next.clone();
            if Instant::now() >= end {
                return Err("pick_admission_unavailable".into());
            }
        }
    }
}

fn admission(row: &Value, pick: &Saved, local: bool) -> Result<Option<PickAdmission>, String> {
    let claim = &row["chain"][Admission::FILE];
    if claim["batch_id"] != pick.id() || is_origin_copy(row) {
        return Ok(None);
    }
    let run = row["run_id"].as_str().ok_or("pick_admission_conflict")?;
    let admission: Receipt<Admission> =
        serde_json::from_value(claim.clone()).map_err(|_| "pick_admission_conflict")?;
    if row["role"] != "implement"
        || row["status"] == "refused"
        || claim.get("fetched_from").is_some()
        || !receipts::picked_admission(&pick.receipt, &pick.input.card, &admission, run)
    {
        return Err("pick_admission_conflict".into());
    }
    let receipt = &row["chain"][Pick::FILE];
    let has_pick = if receipt.is_null() {
        false
    } else {
        let observed: Receipt<Pick> =
            serde_json::from_value(receipt.clone()).map_err(|_| "pick_admission_conflict")?;
        if observed != pick.record_for_run(run) || receipt.get("fetched_from").is_some() {
            return Err("pick_admission_conflict".into());
        }
        true
    };
    Ok(Some(PickAdmission {
        local,
        run: run.into(),
        computer: admission.detail.computer,
        has_pick,
    }))
}
