//! The feeder's single waiting pick and its immutable launch inputs.
use super::{receipts, selection::Prerequisites, specs};
use chrono::{DateTime, Duration, Utc};
use pg_worker_core::run::{
    chain_record::{self, Common, Item, Pick, Receipt},
    record::{new_run_id, run_dir, valid_run_id},
    record_file::{self, ReadError},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

const CURRENT: &str = "waiting-pick";
const INPUT: &str = "pick-input.json";
const ANSWER: &str = "pick-run.json";
const CURSOR: &str = "pick-admission-cursor.json";
const REASON: &str = "eligible batch selected by the feeder";
pub(super) const REFUSAL_PENDING_OWNER: &str = "refused_pending_owner";

/// Locate the feeder's private state for trial selection and spawn admission.
pub(super) fn state_path(home: &Path) -> std::path::PathBuf {
    home.join(".local/state/plangraph/feeder")
}

/// Identify an unsettled local pick whose authorization window has not ended.
pub(super) fn has_current_pick(state: &Path) -> Result<bool, String> {
    let Some(saved) = current(state)? else {
        return Ok(false);
    };
    let settled = saved.answer(state)?.is_some();
    Ok(!settled
        && Utc::now() < saved.receipt.detail.expires
        && !matches!(saved.receipt.common.state.as_str(), "expired" | "refused"))
}

pub(super) enum PickFailure {
    Unsent(String),
    Refused(String),
    Uncertain,
}

pub(super) struct PickAdmission {
    pub run: String,
    pub computer: String,
    pub started: bool,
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
    Ok(run_dir(state, id).map_err(|_| "unknown_pick")?.join(name))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|_| "pick serialization failed")?;
    crate::atomic::write(path, &bytes).map_err(|_| "pick state write failed".into())
}

fn write_receipt(state: &Path, row: &Receipt<Pick>) -> Result<(), String> {
    chain_record::write(state, row).map_err(|_| "pick receipt write failed".into())
}

fn now(at: i64) -> Result<DateTime<Utc>, String> {
    DateTime::from_timestamp(at, 0).ok_or_else(|| "invalid pick clock".into())
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn safe(text: &str) -> bool {
    pg_worker_core::redact::redact(text) == text
}

fn safe_value(value: &Value, text_is_safe: &impl Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => text_is_safe(text),
        Value::Array(rows) => rows.iter().all(|value| safe_value(value, text_is_safe)),
        Value::Object(fields) => fields
            .iter()
            .all(|(key, value)| safe(key) && safe_value(value, text_is_safe)),
        _ => true,
    }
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
                && safe(key)
        })
}

fn revision(row: &Value) -> Option<&str> {
    row["updated_at"]
        .as_str()
        .filter(|rev| DateTime::parse_from_rfc3339(rev).is_ok())
}

fn item_hold(repo: &Path, snapshot: &Prerequisites<'_>, item: &Value) -> Result<(), &'static str> {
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
    // These are the item's assignment fields. Epochs, evidence and other items'
    // context are neither launch instructions nor material to copy into the pick.
    if ["key", "title", "description", "note", "done_criteria"]
        .iter()
        .any(|name| !safe_value(&item[name], &safe))
    {
        return Err("touches_secrets");
    }
    specs::pick_refusal(repo, item)
}

impl Input {
    fn from_decision(row: &Value) -> Option<Self> {
        let card = row["card"].as_object()?;
        let brief = row["brief"].as_str()?;
        // Placement owns the destination's cap. The simulation used the local cap.
        let mut card = card.clone();
        card.remove("writer_cap");
        Some(Self {
            card: Value::Object(card),
            brief: brief.into(),
        })
    }

    fn is_safe(&self) -> bool {
        let paths = ["repo", "review_dir", "writer_status_path"]
            .into_iter()
            .filter_map(|name| self.card[name].as_str())
            .collect();
        let commits = BTreeSet::new();
        let safe_text = |text: &str| {
            pg_worker_core::redact::redact_review_answer(text, &commits, &paths) == text
        };
        safe_value(&self.card, &safe_text) && safe_text(&self.brief)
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
    ) -> Result<(), &'static str> {
        if self.receipt.common.items.len() != 1 {
            return Err("pick_roster_unsupported");
        }
        for item in &self.receipt.common.items {
            let row = snapshot.member(&item.key).ok_or("item_changed")?;
            item_hold(repo, snapshot, row)?;
            if revision(row).is_none()
                || !self.receipt.detail.matches_item(item, row)
                || json!(wish(row)) != self.receipt.detail.wish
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

    /// Durably authorize one dispatch with this request's identity and time.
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
        if giver.is_empty() || giver.chars().any(char::is_control) || !safe(giver) {
            return Err("start_giver_unavailable".into());
        }
        self.receipt.pin_batch_steps(steps)?;
        self.receipt.common.state = "dispatching".into();
        self.receipt.common.reason = Some("waiting for launch admission".into());
        self.receipt.common.time = now(at)?;
        self.receipt.detail.start_given_by = giver.into();
        self.receipt.common.attempt += 1;
        write_receipt(state, &self.receipt)
    }

    /// Keep proof that the spawner was never called until the hourly charge is withdrawn.
    pub(super) fn withdraw_unsent(&mut self, state: &Path, at: i64) -> Result<(), String> {
        if self.receipt.common.state != "withdrawing" {
            self.receipt.common.state = "withdrawing".into();
            self.receipt.common.attempt += 1;
            write_receipt(state, &self.receipt)?;
        }
        super::start_record::withdraw(state, at, self.status_path()?)?;
        self.defer(state, true, REASON)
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
        let mut receipt = self.receipt.clone();
        receipt.common.writer_run_id = run.into();
        receipt.common.attempt = 1;
        receipt.common.state = "picked".into();
        receipt.common.reason = Some(REASON.into());
        receipt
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

    /// Save the run whose owner has confirmed this authorization.
    pub(super) fn link(&self, state: &Path, run: &str, computer: &str) -> Result<Value, String> {
        if !valid_run_id(run) {
            return Err("pick run id invalid".into());
        }
        let answer = json!({"pick_id":self.id(), "pick_digest":self.digest(),
            "run_id":run, "computer":computer, "owner_receipt_pending":false});
        write_json(&file(state, self.id(), ANSWER)?, &answer)?;
        Ok(answer)
    }

    pub(super) fn cursor(&self, state: &Path) -> Result<Value, String> {
        match record_file::read_json(&file(state, self.id(), CURSOR)?) {
            Ok(cursor) if cursor.is_object() => Ok(cursor),
            Err(ReadError::Missing) => Ok(json!({})),
            _ => Err("pick admission cursor unreadable".into()),
        }
    }

    pub(super) fn save_cursor(&self, state: &Path, cursor: &Value) -> Result<(), String> {
        write_json(&file(state, self.id(), CURSOR)?, cursor)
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

/// Keep the selectable proposal for one item, with an exact revision from Keeper.
fn proposal(
    repo: &Path,
    ready: &Value,
    snapshot: &Prerequisites<'_>,
    row: &Value,
) -> Option<(Input, Vec<Item>, String)> {
    let input = Input::from_decision(row)?;
    let keys = row["item_keys"].as_array()?;
    let roster = receipts::roster(&input.card["item_keys"], &input.card["item_key"])?;
    if keys.len() != 1
        || keys.len() != roster.len()
        || !input.is_safe()
        || input.card["run_kind"] != "native-codex"
    {
        return None;
    }
    let mut batch_wish = None;
    let ready = ready["items"].as_array()?;
    let mut items = Vec::new();
    for key in keys {
        let key = key.as_str()?;
        if !roster.contains(key) {
            return None;
        }
        let row = snapshot.member(key)?;
        item_hold(repo, snapshot, row).ok()?;
        let rev = revision(row)?;
        // Selection and the authoritative reread must describe the same revision.
        if revision(ready.iter().find(|row| row["key"] == key)?) != Some(rev) {
            return None;
        }
        let member_wish = wish(row)?;
        if *batch_wish.get_or_insert(member_wish) != member_wish {
            return None;
        }
        items.push(Item {
            key: key.into(),
            revision: rev.into(),
        });
    }
    Some((input, items, batch_wish?.into()))
}

pub(super) fn record(
    state: &Path,
    repo: &Path,
    at: i64,
    ready: &Value,
    snapshot: &Prerequisites<'_>,
    decision: &Value,
) -> Result<Value, String> {
    fs::create_dir_all(state).map_err(|_| "pick state unavailable")?;
    let pointer = state.join(CURRENT);
    let _guard = crate::atomic::try_lock(&pointer).map_err(|_| "pick state busy")?;
    if let Some(mut saved) = current(state)? {
        if matches!(
            saved.receipt.common.state.as_str(),
            "dispatching" | "withdrawing" | REFUSAL_PENDING_OWNER
        ) && !saved.expired(at)
            && saved.answer(state)?.is_none()
        {
            return Ok(Value::Null);
        }
        if saved.receipt.common.state == "picked" {
            let expired = if saved.expired(at) {
                Some("pick_expired")
            } else {
                saved.validate(repo, snapshot).err().or_else(|| {
                    decision["would_start"]
                        .as_array()?
                        .iter()
                        .find(|row| {
                            row["item_keys"].as_array().is_some_and(|keys| {
                                keys.iter().filter_map(Value::as_str).eq(saved.keys())
                            })
                        })
                        .and_then(|row| {
                            (!saved.matches_decision(row)).then_some("pick_digest_changed")
                        })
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
    let item_start_digest = snapshot
        .member(&items[0].key)
        .map(Pick::item_start_digest)
        .ok_or("item_changed")?;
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
            item_start_digest: Some(item_start_digest),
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
