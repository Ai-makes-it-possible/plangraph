//! The feeder's single waiting pick and its immutable launch inputs.
use super::{adapters::Adapters, receipts, selection::Prerequisites, specs, Transport};
use chrono::{DateTime, Duration, Utc};
use pg_worker_core::run::{
    chain_record::{
        self, Common, Item, Pick, Receipt, PICK_NOT_STORED, PICK_REASON as REASON,
        SUPERVISOR_START_FAILED,
    },
    record::{new_run_id, run_dir, valid_run_id},
    record_file::{self, ReadError},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const CURRENT: &str = "waiting-pick";
const INPUT: &str = "pick-input.json";
const ANSWER: &str = "pick-run.json";
const CURSOR: &str = "pick-admission-cursor.json";
pub(super) const INELIGIBLE_PROPOSAL: &str = "trial_pick_ineligible";
pub(super) const PREPARING_DISPATCH: &str = "preparing_dispatch";
pub(super) const REFUSAL_PENDING_OWNER: &str = "refused_pending_owner";
pub(super) const WITHDRAWING_DISPATCH: &str = "withdrawing_dispatch";
pub(super) const NOT_STARTED: &str = "not started";

pub(super) enum PickFailure {
    Unsent(String),
    Refused(String),
    Uncertain,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PickAdmission {
    pub run: String,
    pub computer: String,
    pub started: bool,
}

pub(super) enum OwnerPick {
    Missing,
    Pending,
    Found(PickAdmission),
}

#[derive(Deserialize, Serialize)]
pub(super) struct OwnerScan {
    attempt: u64,
    pub cursor: u64,
    pub found: Option<PickAdmission>,
}

pub(super) struct Saved {
    pub receipt: Receipt<Pick>,
    pub input: Input,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Input {
    pub card: Value,
    pub brief: String,
}

fn read_error(e: ReadError) -> &'static str {
    match e {
        ReadError::Missing => "pick input missing",
        ReadError::Invalid => "pick input unreadable",
    }
}

fn file(state: &Path, id: &str, name: &str) -> Result<std::path::PathBuf, String> {
    Ok(run_dir(state, id).map_err(|_| PICK_NOT_STORED)?.join(name))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|_| "pick serialization failed")?;
    crate::atomic::write(path, &bytes).map_err(|_| "pick state write failed".into())
}

/// Write a pick receipt and report any publication error to the caller.
fn write_receipt(state: &Path, row: &Receipt<Pick>) -> Result<(), String> {
    chain_record::write(state, row).map_err(|_| "pick receipt write failed".to_owned())?;
    #[cfg(test)]
    if row.common.state == "dispatching" {
        tests::after_dispatch_publication(state).map_err(|_| "pick receipt write failed")?;
    }
    Ok(())
}

fn now(at: i64) -> Result<DateTime<Utc>, String> {
    DateTime::from_timestamp(at, 0).ok_or_else(|| "invalid pick clock".into())
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn wish(row: &Value) -> Option<&str> {
    fn labeled(text: &str) -> Option<&str> {
        let (name, value) = text.split_once(": ")?;
        matches!(name.to_ascii_lowercase().as_str(), "wish" | "serves")
            .then_some(value.trim().trim_matches('"').trim_matches('`'))
    }
    row["wish"]
        .as_str()
        .or_else(|| row["serves"].as_str())
        .or_else(|| {
            ["note", "description"].into_iter().find_map(|field| {
                row[field]
                    .as_str()?
                    .lines()
                    .find_map(|line| labeled(line.trim_start_matches([' ', '-'])))
            })
        })
        .filter(|key| {
            key.rsplit(':')
                .next()
                .is_some_and(|key| key.starts_with("WISH-"))
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":-_.".contains(&b))
        })
}

fn revision(row: &Value) -> Option<&str> {
    row["updated_at"]
        .as_str()
        .filter(|rev| DateTime::parse_from_rfc3339(rev).is_ok())
}

/// Check Keeper strings in their original form and structured assignments as rendered JSON.
fn has_credential(value: &Value) -> bool {
    use pg_worker_core::redact::redact_record_field;
    let masked = |text: &str| redact_record_field(text) != text;
    match value {
        Value::String(text) => masked(text),
        Value::Array(rows) => rows.iter().any(has_credential),
        Value::Object(fields) => {
            masked(&value.to_string())
                || fields
                    .iter()
                    .any(|(key, value)| masked(key) || has_credential(value))
        }
        _ => false,
    }
}

/// Refuse Keeper text that would be masked in the brief or the pick's wish.
fn check_item_text(item: &Value) -> Result<(), &'static str> {
    if [
        "key",
        "title",
        "description",
        "note",
        "done_criteria",
        "wish",
        "serves",
    ]
    .into_iter()
    .any(|field| has_credential(&item[field]))
    {
        return Err("touches_secrets");
    }
    let task = super::decode_task(item).map_err(|_| "item_changed")?;
    if super::BRIEF_METADATA
        .iter()
        .any(|field| task.fields.get(*field).is_some_and(has_credential))
    {
        return Err("touches_secrets");
    }
    Ok(())
}

/// Apply the trial gates to the authoritative Keeper item and its selected write set.
fn item_hold(
    repo: &Path,
    snapshot: &Prerequisites<'_>,
    item: &Value,
    files: &Value,
) -> Result<(), &'static str> {
    let claimed = matches!(
        item["state"].as_str(),
        Some("claimed" | "running" | "in_review")
    );
    if claimed
        || item["claimed_by"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    {
        return Err("item_claimed");
    }
    if item["operator"] == true
        || item["operator"] == 1
        || item["waits_on_operator"] == true
        || !snapshot.parked(item).is_empty()
    {
        return Err("waits_for_owner");
    }
    if !matches!(item["state"].as_str(), Some("open" | "ready")) {
        return Err("item_changed");
    }
    check_item_text(item)?;
    specs::pick_refusal(repo, item, files)
}

impl Input {
    fn from_decision(row: &Value) -> Option<Self> {
        let card = row["card"].as_object()?;
        let brief = row["brief"].as_str()?;
        Some(Self {
            card: Value::Object(card.clone()),
            brief: brief.into(),
        })
    }

    /// Only a native batch with a writer cap can use a trial proposal slot.
    pub(super) fn eligible(row: &Value) -> Option<Self> {
        Self::from_decision(row).filter(|input| {
            cfg!(target_os = "linux")
                && input.card["run_kind"] == "native-codex"
                && input.card["writer_cap"].as_u64().is_some_and(|cap| cap > 0)
        })
    }

    fn pin(&mut self, id: &str, base: &Value) -> Option<()> {
        use pg_worker_core::writer_batch_input::PREFIX;
        let old = Path::new(self.card["writer_status_path"].as_str()?);
        let directory = old.parent()?.parent()?.join(id);
        let status = directory.join("status.txt");
        let mut brief: Value = serde_json::from_str(self.brief.strip_prefix(PREFIX)?).ok()?;
        brief["run"]["status_file"] = json!(status);
        self.brief = format!("{PREFIX}{brief}");
        self.card["writer_status_path"] = json!(status);
        self.card["review_dir"] = json!(directory);
        self.card["base_ref"] = base.clone();
        Some(())
    }

    fn digests(&self) -> (String, String) {
        (digest(self.card.to_string()), digest(&self.brief))
    }
}

impl Saved {
    pub(super) fn read(state: &Path, id: &str) -> Result<Option<Self>, String> {
        if !valid_run_id(id) {
            return Ok(None);
        }
        let Some(receipt) =
            chain_record::read::<Pick>(state, id).map_err(|_| "pick receipt unreadable")?
        else {
            return Ok(None);
        };
        let bytes = record_file::read_bytes(&file(state, id, INPUT)?).map_err(read_error)?;
        let input: Input = serde_json::from_slice(&bytes).map_err(|_| "pick input unreadable")?;
        let saved = Self { receipt, input };
        if saved.receipt.common.batch_id != id || !saved.matches_input(&saved.input) {
            return Err("pick_digest_changed".into());
        }
        Ok(Some(saved))
    }

    pub(super) fn id(&self) -> &str {
        &self.receipt.common.batch_id
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &str> {
        self.receipt
            .common
            .items
            .iter()
            .map(|item| item.key.as_str())
    }

    pub(super) fn matches_decision(&self, row: &Value) -> bool {
        Input::from_decision(row).is_some_and(|mut input| {
            input.pin(self.id(), &self.input.card["base_ref"]).is_some()
                && self.matches_input(&input)
        })
    }

    /// Compare this pick with any new proposal for its roster, including a filtered proposal.
    fn proposal_changed(&self, decision: &Value) -> bool {
        decision["skipped"].as_array().is_some_and(|skipped| {
            skipped.iter().any(|row| {
                row["reason"] == INELIGIBLE_PROPOSAL
                    && self.keys().any(|key| row["item_key"] == key)
            })
        }) || decision["would_start"].as_array().is_some_and(|rows| {
            rows.iter()
                .find(|row| {
                    row["item_keys"]
                        .as_array()
                        .is_some_and(|keys| keys.iter().filter_map(Value::as_str).eq(self.keys()))
                })
                .is_some_and(|row| !self.matches_decision(row))
        })
    }

    /// Require ready and the fresh snapshot to agree on each selected item's current revision.
    pub(super) fn matches_ready(&self, ready: &Value, snapshot: &Prerequisites<'_>) -> bool {
        let Some(rows) = ready["items"].as_array() else {
            return false;
        };
        rows.len() == self.receipt.common.items.len()
            && self.receipt.common.items.iter().all(|item| {
                snapshot
                    .member(&item.key)
                    .and_then(revision)
                    .is_some_and(|current| {
                        rows.iter()
                            .any(|row| row["key"] == item.key && revision(row) == Some(current))
                    })
            })
    }

    /// Check the ready view as well as the authoritative copy of the stored roster.
    pub(super) fn check_ready_text(&self, ready: &Value) -> Result<(), &'static str> {
        ready["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| self.keys().any(|key| row["key"] == key))
            .try_for_each(check_item_text)
    }

    fn matches_input(&self, input: &Input) -> bool {
        let (card, brief) = input.digests();
        self.receipt.detail.card_digest == card && self.receipt.detail.brief_digest == brief
    }

    /// Use the same immutable pick digest as the launcher.
    pub(super) fn digest(&self) -> String {
        self.receipt.pick_digest()
    }

    /// Apply the current owner gates and check the saved selection against Keeper.
    pub(super) fn validate(
        &self,
        repo: &Path,
        snapshot: &Prerequisites<'_>,
    ) -> Result<(), &'static str> {
        if self.receipt.common.items.len() != 1 {
            return Err("pick_roster_unsupported");
        }
        for item in &self.receipt.common.items {
            let row = snapshot.member(&item.key).ok_or("item_changed")?;
            item_hold(repo, snapshot, row, &self.input.card["files"])?;
            if revision(row).is_none()
                || !self.receipt.detail.matches_item(row)
                || json!(wish(row)) != self.receipt.detail.wish
                || (self.receipt.detail.previous_unstarted_run.is_none()
                    && self
                        .receipt
                        .detail
                        .item_epoch
                        .is_none_or(|epoch| row["epoch"] != epoch))
            {
                return Err("item_changed");
            }
        }
        Ok(())
    }

    pub(super) fn expired(&self, at: i64) -> bool {
        !(self.receipt.detail.created.timestamp()..self.receipt.detail.expires.timestamp())
            .contains(&at)
    }

    /// Use the same reserved status path for booking, withdrawal and settlement.
    pub(super) fn status_path(&self) -> Result<&str, String> {
        self.input.card["writer_status_path"]
            .as_str()
            .ok_or_else(|| "pick status path missing".into())
    }

    fn summary(&self, at: i64) -> Value {
        json!({"id":self.id(), "items":self.keys().collect::<Vec<_>>(),
            "wish":self.receipt.detail.wish, "reason":self.receipt.common.reason,
            "age_seconds":at.saturating_sub(self.receipt.detail.created.timestamp())})
    }

    /// Prepare an authorized dispatch whose journal booking has yet to be confirmed.
    pub(super) fn begin(
        &mut self,
        state: &Path,
        giver: &str,
        at: i64,
        steps: &Value,
    ) -> Result<(), String> {
        if self.expired(at) {
            return Err("pick_expired".into());
        }
        if giver.is_empty()
            || giver.chars().any(char::is_control)
            || pg_worker_core::redact::redact(giver) != giver
        {
            return Err("start_giver_unavailable".into());
        }
        self.receipt.pin_batch_steps(steps)?;
        self.receipt.common.state = PREPARING_DISPATCH.into();
        self.receipt.common.reason = Some("waiting for launch admission".into());
        self.receipt.common.time = now(at)?;
        self.receipt.detail.start_given_by = giver.into();
        self.receipt.common.attempt += 1;
        write_receipt(state, &self.receipt)
    }

    /// Persist the send boundary after the journal booking and just before starting the spawner.
    pub(super) fn seal_dispatch(state: &Path, receipt: &mut Receipt<Pick>) -> Result<(), String> {
        let mut sealed = receipt.clone();
        sealed.common.state = "dispatching".into();
        sealed.common.attempt += 1;
        let result = write_receipt(state, &sealed);
        // A directory sync or lifecycle write can fail after the rename. The caller
        // still refuses to send and must withdraw the attempt visible on disk.
        if result.is_ok()
            || chain_record::read::<Pick>(state, &sealed.common.writer_run_id)
                .is_ok_and(|stored| stored.as_ref() == Some(&sealed))
        {
            *receipt = sealed;
        }
        result
    }

    /// Keep proof that the spawner was never called until the hourly charge is withdrawn.
    pub(super) fn withdraw_unsent(&mut self, state: &Path, at: i64) -> Result<(), String> {
        if self.receipt.common.state == "dispatching" {
            self.receipt.common.state = WITHDRAWING_DISPATCH.into();
            self.receipt.common.attempt += 1;
            write_receipt(state, &self.receipt)?;
        }
        let attempt = self.receipt.common.attempt;
        match self.receipt.common.state.as_str() {
            PREPARING_DISPATCH => {
                super::start_record::withdraw_pick(state, at, self.status_path()?, attempt)?
            }
            WITHDRAWING_DISPATCH => {
                // Booking preceded both the seal and the recorded proof of no send.
                let booked = attempt.checked_sub(2).ok_or("pick_state_invalid")?;
                super::start_record::withdraw_pick(state, at, self.status_path()?, booked)?;
            }
            "withdrawing" => super::start_record::withdraw(state, at, self.status_path()?)?,
            _ => return Err("pick_state_invalid".into()),
        }
        Ok(())
    }

    /// Finalize a pick whose launch is known to be absent, once under the pick lock.
    pub(super) fn not_started(&mut self, state: &Path, at: i64) -> Result<(), String> {
        self.receipt.common.state = NOT_STARTED.into();
        self.receipt.common.reason = Some(NOT_STARTED.into());
        self.receipt.common.time = now(at)?;
        self.receipt.common.attempt += 1;
        write_receipt(state, &self.receipt)
    }

    /// Hold the local owner's registration lock while proving the absence of a launch.
    pub(super) fn lock_owner(
        &self,
        spawner: &Path,
    ) -> Result<Option<pg_worker_core::lockfile::LockGuard>, String> {
        let path = chain_record::batch_admission_lock_path(spawner, self.id(), None);
        pg_worker_core::run::record_io::ensure_private_dir(
            path.parent().expect("batch lock directory"),
        )
        .and_then(|()| pg_worker_core::lockfile::try_lock(&path).map_err(std::io::Error::other))
        .map_err(|_| "pick_admission_unavailable".into())
    }

    /// Replace a verified unstarted run once, with a fresh authorization on the next request.
    pub(super) fn defer_unstarted(
        &mut self,
        state: &Path,
        run: String,
        reason: &str,
    ) -> Result<(), String> {
        let retry = self.receipt.detail.previous_unstarted_run.is_none();
        if retry {
            self.receipt.detail.previous_unstarted_run = Some(run);
        }
        self.defer(state, retry, reason)
    }

    /// Book the verified owner outcome and return the linked answer if a supervisor started.
    pub(super) fn settle(
        &mut self,
        state: &Path,
        found: PickAdmission,
        at: i64,
    ) -> Result<Option<Value>, String> {
        use super::start_record;

        if !found.started {
            let reason = SUPERVISOR_START_FAILED;
            start_record::verified_unstarted(state, at, self.status_path()?, &found.run, reason)?;
            if self.expired(at) {
                self.defer(state, false, reason)?;
            } else {
                self.defer_unstarted(state, found.run, reason)?;
            }
            return Ok(None);
        }
        start_record::result(
            state,
            at,
            self.status_path()?,
            Ok(&json!({"run_id":found.run,"status":"started"})),
        )?;
        self.link(state, &found.run, &found.computer).map(Some)
    }

    /// Keep the definitive refusal while checking whether the owner registered an unstarted run.
    pub(super) fn remember_refusal(&mut self, state: &Path, reason: &str) -> Result<(), String> {
        self.receipt.common.state = REFUSAL_PENDING_OWNER.into();
        self.receipt.common.reason = Some(reason.into());
        self.receipt.common.attempt += 1;
        write_receipt(state, &self.receipt)
    }

    /// Return an unsent pick to waiting, or persist a definitive refusal.
    pub(super) fn defer(&mut self, state: &Path, retry: bool, reason: &str) -> Result<(), String> {
        self.receipt.common.state = if retry { "picked" } else { "refused" }.into();
        self.receipt.common.reason = Some(if retry { REASON } else { reason }.into());
        if retry {
            self.receipt.common.time = self.receipt.detail.created;
            self.receipt.detail.start_given_by.clear();
        }
        self.receipt.common.attempt += 1;
        write_receipt(state, &self.receipt)
    }

    pub(super) fn record_for_run(&self, run: &str) -> Receipt<Pick> {
        self.receipt.for_run(run)
    }

    pub(super) fn answer(&self, state: &Path) -> Result<Option<Value>, String> {
        match record_file::read_json(&file(state, self.id(), ANSWER)?) {
            Ok(row)
                if row["pick_id"] == self.id()
                    && row["pick_digest"] == self.digest()
                    && row["run_id"].as_str().is_some_and(valid_run_id) =>
            {
                Ok(Some(row))
            }
            Ok(_) | Err(ReadError::Invalid) => Err("pick run unreadable".into()),
            Err(ReadError::Missing) => Ok(None),
        }
    }

    /// Read the local admission that backs a settled answer.
    pub(super) fn answered_admission(
        &self,
        spawner: &Path,
        answer: &Value,
    ) -> Result<Option<Receipt<chain_record::Admission>>, String> {
        let run = answer["run_id"].as_str().ok_or("pick_admission_conflict")?;
        let admission = chain_record::read::<chain_record::Admission>(spawner, run)
            .map_err(|_| "pick admission unreadable")?;
        if admission.as_ref().is_some_and(|admission| {
            !receipts::picked_admission(&self.receipt, &self.input.card, admission, run)
        }) {
            return Err("pick_admission_conflict".into());
        }
        Ok(admission)
    }

    /// Save the run whose owner has confirmed this authorization.
    pub(super) fn link(&self, state: &Path, run: &str, computer: &str) -> Result<Value, String> {
        if !valid_run_id(run) {
            return Err("pick run id invalid".into());
        }
        let answer = json!({"pick_id":self.id(), "pick_digest":self.digest(),
            "run_id":run, "computer":computer});
        write_json(&file(state, self.id(), ANSWER)?, &answer)?;
        Ok(answer)
    }

    /// Resume only a scan that saved evidence and cursor together for this attempt.
    pub(super) fn owner_scan(&self, state: &Path) -> Result<OwnerScan, String> {
        let attempt = self.receipt.common.attempt;
        match record_file::read_json(&file(state, self.id(), CURSOR)?) {
            Ok(row) if row["attempt"] == attempt => {
                if row.get("found").is_none() {
                    return Err("pick admission cursor unreadable".into());
                }
                serde_json::from_value::<OwnerScan>(row)
                    .ok()
                    .ok_or_else(|| "pick admission cursor unreadable".into())
            }
            Ok(_) | Err(ReadError::Missing) => Ok(OwnerScan {
                attempt,
                cursor: 0,
                found: None,
            }),
            Err(ReadError::Invalid) => Err("pick admission cursor unreadable".into()),
        }
    }

    /// Keep the unique match alongside the cursor so replay can compare it to later pages.
    pub(super) fn save_owner_scan(&self, state: &Path, scan: &OwnerScan) -> Result<(), String> {
        write_json(&file(state, self.id(), CURSOR)?, scan)
    }
}

fn current(state: &Path) -> Result<Option<Saved>, String> {
    match record_file::read_json(&state.join(CURRENT)) {
        Ok(value) => {
            let id = value.as_str().ok_or("waiting pick unreadable")?;
            Saved::read(state, id)?
                .map(Some)
                .ok_or_else(|| "waiting pick missing".into())
        }
        Err(ReadError::Missing) => Ok(None),
        Err(ReadError::Invalid) => Err("waiting pick unreadable".into()),
    }
}

pub(super) fn waiting(state: &Path, at: i64) -> Result<Value, String> {
    Ok(current(state)?
        .filter(|saved| saved.receipt.common.state == "picked" && !saved.expired(at))
        .map_or(Value::Null, |saved| saved.summary(at)))
}

/// Require a pickable item and the same revision in ready and the authoritative snapshot.
pub(super) fn eligible_item<'a>(
    repo: &Path,
    snapshot: &Prerequisites<'a>,
    ready: &Value,
    files: &Value,
) -> Result<(Item, &'a str), &'static str> {
    let key = ready["key"].as_str().ok_or("item_changed")?;
    let row = snapshot.member(key).ok_or("item_changed")?;
    item_hold(repo, snapshot, row, files)?;
    check_item_text(ready)?;
    let rev = revision(row).ok_or("item_changed")?;
    if revision(ready) != Some(rev) {
        return Err("item_changed");
    }
    Ok((
        Item {
            key: key.into(),
            revision: rev.into(),
        },
        wish(row).ok_or("pick_wish_missing")?,
    ))
}

/// Keep the selectable proposal for one item, with an exact revision from Keeper.
fn proposal(
    repo: &Path,
    ready: &Value,
    snapshot: &Prerequisites<'_>,
    row: &Value,
) -> Option<(Input, Vec<Item>, String)> {
    let input = Input::eligible(row)?;
    let [key] = row["item_keys"].as_array()?.as_slice() else {
        return None;
    };
    let key = key.as_str()?;
    let roster = receipts::roster(&input.card["item_keys"], &input.card["item_key"])?;
    if roster.len() != 1 || !roster.contains(key) {
        return None;
    }
    let ready = ready["items"]
        .as_array()?
        .iter()
        .find(|row| row["key"] == key)?;
    let (item, wish) = eligible_item(repo, snapshot, ready, &input.card["files"]).ok()?;
    Some((input, vec![item], wish.into()))
}

/// Publish an eligible waiting pick under the lock shared with explicit dispatch.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    state: &Path,
    spawner: &Path,
    repo: &Path,
    at: i64,
    ready: &Value,
    snapshot: &Prerequisites<'_>,
    decision: &Value,
    owner: &Adapters<'_, impl Transport>,
) -> Result<Value, String> {
    fs::create_dir_all(state).map_err(|_| "pick state unavailable")?;
    let pointer = state.join(CURRENT);
    let _guard = lock(state)?;
    if let Some(mut saved) = current(state)? {
        if matches!(
            saved.receipt.common.state.as_str(),
            PREPARING_DISPATCH | WITHDRAWING_DISPATCH | "withdrawing"
        ) {
            let _tick = super::runtime::state::lock(state)?;
            saved.withdraw_unsent(state, at)?;
            saved.not_started(state, at)?;
            return Ok(Value::Null);
        }
        if matches!(
            saved.receipt.common.state.as_str(),
            "dispatching" | REFUSAL_PENDING_OWNER
        ) {
            let returned = match saved.answer(state)? {
                Some(answer) => match saved.answered_admission(spawner, &answer)? {
                    Some(admission) if admission.common.state == "released" => {
                        matches!(owner.admission_holds_claim(spawner, &admission), Ok(false))
                    }
                    _ => false,
                },
                None if at >= saved.receipt.detail.expires.timestamp() => {
                    if let Ok(Some(_owner)) = saved.lock_owner(spawner) {
                        match owner.recover_pick(spawner, &saved) {
                            Ok(OwnerPick::Found(found)) => {
                                let _tick = super::runtime::state::lock(state)?;
                                saved.settle(state, found, at)?;
                            }
                            Ok(OwnerPick::Missing) => saved.not_started(state, at)?,
                            _ => (),
                        }
                    }
                    return Ok(Value::Null);
                }
                None => false,
            };
            if !returned {
                return Ok(Value::Null);
            }
        }
        if saved.receipt.common.state == "picked" {
            let expired = if saved.expired(at) {
                Some("pick_expired")
            } else {
                saved
                    .validate(repo, snapshot)
                    .and_then(|()| saved.check_ready_text(ready))
                    .err()
                    .or_else(|| {
                        saved
                            .proposal_changed(decision)
                            .then_some("pick_digest_changed")
                    })
            };
            match expired {
                None => return Ok(saved.summary(at)),
                Some(reason) => {
                    saved.receipt.common.attempt += 1;
                    saved.receipt.common.state = "expired".into();
                    saved.receipt.common.reason = Some(reason.into());
                    saved.receipt.common.time = now(at)?;
                    write_receipt(state, &saved.receipt)?;
                }
            }
        }
    }
    if decision["error"] == true {
        return Ok(Value::Null);
    }
    let Some((mut input, items, wish)) = decision["would_start"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|row| proposal(repo, ready, snapshot, row))
    else {
        return Ok(Value::Null);
    };
    let repository = pg_worker_core::lane_repo::destination_before(
        repo,
        "origin",
        super::deadline::work_deadline(),
    )
    .map_err(|_| "pick repository unavailable")?
    .path;
    let base = pg_worker_core::host_command::capture_before(
        pg_worker_core::workspace_resolver::git_command(repo).args([
            "rev-parse",
            "--verify",
            "refs/remotes/origin/main^{commit}",
        ]),
        std::time::Duration::from_secs(5),
        super::deadline::work_deadline(),
    )
    .map_err(|_| "pick base unavailable")?;
    if !base.status.success() {
        return Err("pick base unavailable".into());
    }
    let created = now(at)?;
    let id = new_run_id();
    input
        .pin(&id, &json!(String::from_utf8_lossy(&base.stdout).trim()))
        .ok_or("pick input unavailable")?;
    let (card_digest, brief_digest) = input.digests();
    let item = snapshot.member(&items[0].key).ok_or("item_changed")?;
    let item_epoch = item["epoch"].as_u64().ok_or("item_changed")?;
    let receipt = Receipt {
        common: Common {
            schema: chain_record::SCHEMA,
            batch_id: id.clone(),
            writer_run_id: id.clone(),
            repository,
            items,
            time: created,
            attempt: 1,
            state: "picked".into(),
            reason: Some(REASON.into()),
        },
        detail: Pick {
            wish: json!(wish),
            card_digest,
            brief_digest,
            created,
            expires: created + Duration::hours(1),
            start_given_by: String::new(),
            item_start_digest: Some(Pick::item_start_digest(item)),
            item_epoch: Some(item_epoch),
            batch_steps_digest: None,
            previous_unstarted_run: None,
        },
    };
    write_receipt(state, &receipt)?;
    write_json(&file(state, &id, INPUT)?, &input)?;
    write_json(&pointer, &id)?;
    Ok(Saved { receipt, input }.summary(at))
}

/// Serialize explicit starts with changes to the waiting pick.
pub(super) fn lock(state: &Path) -> Result<fs::File, String> {
    crate::atomic::try_lock(&state.join(CURRENT)).map_err(|_| "pick state busy".into())
}

pub(super) fn omit_inputs(row: &mut Value) {
    fn omit(row: &mut Value) {
        if let Some(row) = row.as_object_mut() {
            row.remove("card");
            row.remove("brief");
        }
    }
    omit(row);
    if let Some(rows) = row["would_start"].as_array_mut() {
        rows.iter_mut().for_each(omit);
    }
}

#[cfg(test)]
#[path = "picks_authorization_tests.rs"]
mod tests;
