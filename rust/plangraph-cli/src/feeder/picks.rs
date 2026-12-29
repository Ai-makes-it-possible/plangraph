//! The feeder's single waiting pick and its immutable launch inputs.
use super::{adapters::Adapters, receipts, selection::Prerequisites, specs, Transport};
use crate::spec::prerequisite_git::Inventory;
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

/// The Keeper selection and fixture requirement verified against one pinned spec packet.
pub(super) struct Candidate<'a> {
    pub(super) item: Item,
    pub(super) wish: &'a str,
    pub(super) fixture: bool,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct PickAdmission {
    pub run: String,
    pub computer: String,
    pub started: bool,
    #[serde(default)]
    pub finished: bool,
}

impl PickAdmission {
    /// Registration alone cannot settle a start that is still waiting for its supervisor.
    pub(super) fn settleable(&self) -> bool {
        self.started || self.finished
    }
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

/// Apply the trial's Keeper gates to the authoritative item.
fn item_hold(snapshot: &Prerequisites<'_>, item: &Value) -> Result<(), &'static str> {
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
    Ok(())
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

    /// Pin the batch inputs and give a new pick the same unique name in its card and brief.
    fn pin(&mut self, id: &str, base: &str, pick_lane: bool) -> Option<()> {
        use pg_worker_core::writer_batch_input::PREFIX;
        let old = Path::new(self.card["writer_status_path"].as_str()?);
        let directory = old.parent()?.parent()?.join(id);
        let status = directory.join("status.txt");
        let mut brief: Value = serde_json::from_str(self.brief.strip_prefix(PREFIX)?).ok()?;
        brief["run"]["status_file"] = json!(status);
        brief["run"]["base"] = json!(base);
        if pick_lane {
            let suffix = pg_worker_core::feeder::lane::pick_suffix(id)?;
            let branch = self.card["push_ref"]
                .as_str()?
                .strip_prefix("refs/heads/lane/")?;
            let name = format!("{branch}-{suffix}");
            self.card["push_ref"] = json!(format!("refs/heads/lane/{name}"));
            brief["run"]["name"] = json!(name);
        }
        self.brief = format!("{PREFIX}{brief}");
        self.card["writer_status_path"] = json!(status);
        self.card["review_dir"] = json!(directory);
        self.card["base_ref"] = json!(chain_record::PICK_BASE_REF);
        self.card["batch_steps"] = json!({"base":base});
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

    /// Compare fresh eligibility using the original pick's commit and paths.
    pub(super) fn matches_decision(&self, row: &Value) -> bool {
        // A pick saved before per-pick lanes must still replay the inputs it authorized.
        let pick_lane = self.input.card["push_ref"] != row["card"]["push_ref"];
        self.input.card["batch_steps"]["base"]
            .as_str()
            .is_some_and(|base| {
                Input::from_decision(row).is_some_and(|mut input| {
                    input.pin(self.id(), base, pick_lane).is_some() && self.matches_input(&input)
                })
            })
    }

    /// Find the terminal outcome of a proposal or item refusal for this pick's roster.
    fn trial_outcome<'a>(&self, decision: &'a Value) -> Option<(&'static str, &'a str)> {
        for skip in decision["skipped"].as_array().into_iter().flatten() {
            if !self.keys().any(|key| skip["item_key"] == key) {
                continue;
            }
            let Some(reason) = skip["reason"].as_str() else {
                continue;
            };
            if super::writer_order::item_route_refusal(reason) {
                return Some(("refused", reason));
            }
            if reason == INELIGIBLE_PROPOSAL {
                return Some(("expired", "pick_digest_changed"));
            }
            if skip["trial_pick"] == true {
                return Some(("expired", reason));
            }
        }
        let row = &decision["would_start"][0];
        (row["item_keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().filter_map(Value::as_str).eq(self.keys()))
            && !self.matches_decision(row))
        .then_some(("expired", "pick_digest_changed"))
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
    ) -> Result<bool, &'static str> {
        let (item, row) = self.current_item(snapshot)?;
        let (_, tree) = specs::pick_tree(repo)?;
        let fixture = specs::pick_refusal(repo, &tree, row, &self.input.card["files"])?;
        self.validate_revision(item, row)?;
        Ok(fixture)
    }

    /// Read the saved roster's sole item and apply the current Keeper gates.
    fn current_item<'a>(
        &self,
        snapshot: &Prerequisites<'a>,
    ) -> Result<(&Item, &'a Value), &'static str> {
        let [item] = self.receipt.common.items.as_slice() else {
            return Err("pick_roster_unsupported");
        };
        let row = snapshot.member(&item.key).ok_or("item_changed")?;
        item_hold(snapshot, row)?;
        Ok((item, row))
    }

    /// Compare the saved selection with Keeper. A verified retry can follow a claim and release.
    fn validate_revision(&self, item: &Item, row: &Value) -> Result<(), &'static str> {
        let current = revision(row).ok_or("item_changed")?;
        let detail = &self.receipt.detail;
        if !detail.matches_item(row)
            || json!(wish(row)) != detail.wish
            || (detail.previous_unstarted_run.is_none()
                && (current != item.revision
                    || detail.item_epoch.is_none_or(|epoch| row["epoch"] != epoch)))
        {
            return Err("item_changed");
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

    /// Keep the dispatch count and settle its tokens before finalizing an absent launch.
    pub(super) fn finish_missing_dispatch(&mut self, state: &Path, at: i64) -> Result<(), String> {
        let reason = if self.receipt.common.state == REFUSAL_PENDING_OWNER {
            self.receipt
                .common
                .reason
                .as_deref()
                .ok_or("pick_state_invalid")?
        } else {
            NOT_STARTED
        };
        super::start_record::verified_unstarted(state, at, self.status_path()?, None, reason)?;
        self.not_started(state, at)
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
            start_record::verified_unstarted(
                state,
                at,
                self.status_path()?,
                Some(&found.run),
                reason,
            )?;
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

#[derive(Debug)]
pub(super) enum TrialPick {
    Empty,
    Waiting(Value),
    Dispatching(String),
}

/// Read an existing dispatch before the trial spends its budget on new candidates.
pub(super) fn trial_dispatch(
    state: &Path,
    spawner: &Path,
    at: i64,
    owner: &Adapters<'_, impl Transport>,
) -> Result<Option<TrialPick>, String> {
    let Some(saved) = current(state)?.filter(recovering_dispatch) else {
        return Ok(None);
    };
    let guard = crate::atomic::lock_available(&state.join(CURRENT))
        .unwrap_or(false)
        .then(|| lock(state).ok())
        .flatten();
    let Some(_guard) = guard else {
        let observed = owner.observe_pick(spawner, &saved).ok();
        let run = match &observed {
            Some(OwnerPick::Found(found)) => Some(found.run.as_str()),
            _ => None,
        };
        return Ok(Some(dispatching(&saved, run)));
    };
    match current(state)?.filter(recovering_dispatch) {
        Some(mut saved) => reconcile_trial_dispatch(state, spawner, at, owner, &mut saved),
        None => Ok(None),
    }
}

/// Identify saved picks that must be reconciled with the owner before reuse of the slot.
fn recovering_dispatch(saved: &Saved) -> bool {
    matches!(
        saved.receipt.common.state.as_str(),
        "dispatching" | REFUSAL_PENDING_OWNER
    )
}

/// Report the known owner run even before the supervisor reaches its first step.
fn dispatching(saved: &Saved, run: Option<&str>) -> TrialPick {
    let id = saved.id();
    TrialPick::Dispatching(match run {
        Some(run) => format!("pick_in_dispatch: {id} {run}"),
        None => format!("pick_in_dispatch: {id}"),
    })
}

/// A prior answer frees the trial slot once the owner released the exact Keeper epoch.
fn returned_claim(
    owner: &Adapters<'_, impl Transport>,
    spawner: &Path,
    saved: &Saved,
    answer: &Value,
) -> Result<bool, String> {
    Ok(saved
        .answered_admission(spawner, answer)?
        .is_some_and(|admission| {
            admission.common.state == "released"
                && matches!(owner.admission_holds_claim(spawner, &admission), Ok(false))
        }))
}

/// Under the pick lock, settle an ended owner or hold the slot for the existing dispatch.
fn reconcile_trial_dispatch(
    state: &Path,
    spawner: &Path,
    at: i64,
    owner: &Adapters<'_, impl Transport>,
    saved: &mut Saved,
) -> Result<Option<TrialPick>, String> {
    if let Some(answer) = saved.answer(state)? {
        if returned_claim(owner, spawner, saved, &answer)? {
            return Ok(None);
        }
        return Ok(Some(dispatching(saved, answer["run_id"].as_str())));
    }
    let expired = at >= saved.receipt.detail.expires.timestamp();
    if !expired && saved.receipt.common.state == REFUSAL_PENDING_OWNER {
        return Ok(Some(TrialPick::Empty));
    }
    let owner_lock = if expired {
        saved.lock_owner(spawner).ok().flatten()
    } else {
        None
    };
    match owner.recover_pick(spawner, saved) {
        Ok(OwnerPick::Found(found)) if found.finished => {
            let _tick = super::runtime::state::lock(state)?;
            let answer = saved.settle(state, found, at)?;
            if let Some(answer) = answer {
                if returned_claim(owner, spawner, saved, &answer)? {
                    return Ok(None);
                }
                return Ok(Some(dispatching(saved, answer["run_id"].as_str())));
            }
            Ok(Some(TrialPick::Empty))
        }
        Ok(OwnerPick::Found(found)) => Ok(Some(dispatching(saved, Some(&found.run)))),
        Ok(OwnerPick::Missing) if owner_lock.is_some() => {
            let _tick = super::runtime::state::lock(state)?;
            saved.finish_missing_dispatch(state, at)?;
            Ok(Some(TrialPick::Empty))
        }
        _ => Ok(Some(dispatching(saved, None))),
    }
}

/// Require a pickable item and the same revision in ready and the authoritative snapshot.
pub(super) fn eligible_item<'a>(
    repo: &Path,
    tree: &Inventory,
    snapshot: &Prerequisites<'a>,
    ready: &Value,
) -> Result<Candidate<'a>, &'static str> {
    let key = ready["key"].as_str().ok_or("item_changed")?;
    let row = snapshot.member(key).ok_or("item_changed")?;
    item_hold(snapshot, row)?;
    let rev = revision(row).ok_or("item_changed")?;
    if revision(ready) != Some(rev) {
        return Err("item_changed");
    }
    let wish = wish(row).ok_or("pick_wish_missing")?;
    let fixture = specs::pick_refusal(repo, tree, row, &ready["files"])?;
    let item = Item {
        key: key.into(),
        revision: rev.into(),
    };
    Ok(Candidate {
        item,
        wish,
        fixture,
    })
}

/// Settle or publish the waiting pick under the lock shared with explicit dispatch.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    state: &Path,
    spawner: &Path,
    repo: &Path,
    at: i64,
    snapshot: &Prerequisites<'_>,
    decision: &Value,
    selected: Option<(String, Candidate<'_>)>,
    owner: &Adapters<'_, impl Transport>,
) -> Result<TrialPick, String> {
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
            return Ok(TrialPick::Empty);
        }
        if recovering_dispatch(&saved) {
            if let Some(result) = reconcile_trial_dispatch(state, spawner, at, owner, &mut saved)? {
                return Ok(result);
            }
        }
        if saved.receipt.common.state == "picked" {
            let outcome = if saved.expired(at) {
                Some(("expired", "pick_expired"))
            } else {
                saved
                    .current_item(snapshot)
                    .and_then(|(item, row)| saved.validate_revision(item, row))
                    .err()
                    .map(|reason| ("expired", reason))
                    .or_else(|| saved.trial_outcome(decision))
            };
            match outcome {
                None => return Ok(TrialPick::Waiting(saved.summary(at))),
                Some((outcome, reason)) => {
                    saved.receipt.common.attempt += 1;
                    saved.receipt.common.state = outcome.into();
                    saved.receipt.common.reason = Some(reason.into());
                    saved.receipt.common.time = now(at)?;
                    write_receipt(state, &saved.receipt)?;
                }
            }
        }
    }
    if decision["error"] == true {
        return Ok(TrialPick::Empty);
    }
    let Some((base, Candidate { item, wish, .. })) = selected else {
        return Ok(TrialPick::Empty);
    };
    let row = &decision["would_start"][0];
    let Some(mut input) = Input::eligible(row) else {
        return Ok(TrialPick::Empty);
    };
    if row["item_keys"] != json!([item.key])
        || !receipts::roster(&input.card["item_keys"], &input.card["item_key"])
            .is_some_and(|roster| roster.len() == 1 && roster.contains(item.key.as_str()))
    {
        return Ok(TrialPick::Empty);
    }
    let repository = pg_worker_core::lane_repo::destination_before(
        repo,
        "origin",
        super::deadline::work_deadline(),
    )
    .map_err(|_| "pick repository unavailable")?
    .path;
    let created = now(at)?;
    let id = new_run_id();
    input
        .pin(&id, &base, true)
        .ok_or("pick input unavailable")?;
    let (card_digest, brief_digest) = input.digests();
    let current = snapshot.member(&item.key).ok_or("item_changed")?;
    let item_epoch = current["epoch"].as_u64().ok_or("item_changed")?;
    let receipt = Receipt {
        common: Common {
            schema: chain_record::SCHEMA,
            batch_id: id.clone(),
            writer_run_id: id.clone(),
            repository,
            items: vec![item],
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
            item_start_digest: Some(Pick::item_start_digest(current)),
            item_epoch: Some(item_epoch),
            batch_steps_digest: None,
            previous_unstarted_run: None,
        },
    };
    write_receipt(state, &receipt)?;
    write_json(&file(state, &id, INPUT)?, &input)?;
    write_json(&pointer, &id)?;
    Ok(TrialPick::Waiting(Saved { receipt, input }.summary(at)))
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
