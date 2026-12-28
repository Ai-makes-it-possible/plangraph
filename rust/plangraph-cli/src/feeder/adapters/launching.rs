//! Local launch effects and recovery for one feeder writer.
use super::*;
use crate::feeder::{
    backoff,
    deadline::{release_until, Deadlines},
    launch, live,
    picks::{PickFailure, Saved},
    receipts,
};
use pg_worker_core::run::chain_record::{Pick, Receipt};
use std::fs::OpenOptions;
use std::path::PathBuf;

enum Start<'a> {
    Live(&'a BTreeMap<String, u64>),
    Pick(&'a Path, &'a mut Receipt<Pick>),
}

/// Refuse malformed Git origin URLs and URLs with user information.
fn validate_origin_address(origin: &str) -> Result<(), &'static str> {
    if !origin.contains("://") {
        return Ok(());
    }
    let url = url::Url::parse(origin).map_err(|_| "pick origin address is unreadable")?;
    // Git treats a single-letter prefix followed by a slash as a drive path.
    if url.scheme().len() > 1 && (!url.username().is_empty() || url.password().is_some()) {
        return Err("touches_secrets");
    }
    Ok(())
}

pub(super) fn pin_local(cmd: &mut Command, dir: &Path) -> io::Result<()> {
    let path = dir.join("placement.json");
    crate::atomic::write(&path, br#"{"hosts":{},"public_repos":[]}"#)
        .map_err(|_| io::Error::other("cannot write local placement policy"))?;
    cmd.env("PLANGRAPH_OVERFLOW_HOSTS", path);
    Ok(())
}

pub(in crate::feeder) struct Adapters<'a, T> {
    pub keeper: T,
    pub env: &'a Env,
    pub repo: PathBuf,
    pub state: PathBuf,
    pub host: String,
    /// The limits and the record of real starts; `None` for mechanics without a setting.
    pub gate: Option<live::Gate>,
}

/// One cleanup share for settlement, so the claim releases that follow keep their time.
fn settle_deadline(claims: usize) -> Instant {
    let share = |d: Deadlines| release_until(d.hard, Instant::now(), claims as u32 + 1);
    deadlines().map_or_else(batch_call_deadline, share)
}

/// Bound an in-flight keeper call independently of the cutoff for starting batches.
fn batch_call_deadline() -> Instant {
    let cap = Instant::now() + Duration::from_secs(KEEPER_CALL_SECONDS.into());
    deadlines().map_or(cap, |d| cap.min(d.hard))
}

impl<T: Transport> Launch for Adapters<'_, T> {
    fn may_start(&mut self, runs: &[Run], policy: &Policy) -> Result<(), NoStart> {
        super::start_disk::may_start_here(self.env, &self.host, runs, policy)
    }

    /// Admit another attempt only while the tick work window is open.
    fn time_left(&self) -> bool {
        work_deadline().is_none_or(|end| Instant::now() < end)
    }
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
        let result = self
            .keeper
            .call_before(
                "claim?fmt=json",
                Some(json!({"key":key})),
                Some(batch_call_deadline()),
            )
            .map_err(|e| {
                if let Some(code) = e.strip_prefix("item_refused:") {
                    ClaimError::Refused(code.into())
                } else {
                    ClaimError::Unavailable(e)
                }
            })?;
        result["epoch"].as_u64().ok_or_else(|| {
            ClaimError::Unavailable("claim result missing epoch; reconcile claim".into())
        })
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String> {
        self.release_pending(key, epoch, 1)
    }
    fn release_pending(&mut self, key: &str, epoch: u64, pending: u32) -> Result<(), String> {
        let end = deadlines().map(|d| release_until(d.hard, Instant::now(), pending));
        release_before(&self.keeper, key, epoch, end)
    }
    /// Check the current roster from Keeper after claim and rival reads.
    fn parked(&mut self, claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        let snapshot =
            self.keeper
                .call_before("snapshot?fmt=json", None, Some(batch_call_deadline()))?;
        let prerequisites = selection::Prerequisites::read(&snapshot)?;
        Ok(claims
            .iter()
            .flat_map(|(key, epoch)| {
                prerequisites
                    .member(key)
                    .filter(|row| row["state"] == "claimed" && row["epoch"] == *epoch)
                    .map_or_else(
                        || {
                            vec![json!({"item_key":key,"input_id":key,"owner":null,
                    "reason":"prerequisite_authority_missing"})]
                        },
                        |row| prerequisites.parked(row),
                    )
            })
            .collect())
    }
    fn reserve(&mut self, claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        let end = Some(batch_call_deadline());
        backoff::reserve(&self.keeper, &self.state, &self.host, claims, end)
    }
    fn start_hold(&mut self) -> Option<(String, bool)> {
        self.gate.as_ref().and_then(live::Gate::hold)
    }
    fn record_start(&mut self, items: &[Task], status: &str) -> Result<(), (String, bool)> {
        let written = self
            .gate
            .as_ref()
            .map_or(Ok(()), |g| g.record_start(items, status));
        if written.is_err() {
            // No writer can have the reserved status file yet.
            let _ = fs::remove_file(status);
        }
        written
    }
    fn revoked(&mut self) -> Option<(String, bool)> {
        self.gate.as_ref().and_then(|gate| gate.stopped.take())
    }
    fn record_result(&mut self, status: &str, answer: Result<&Value, &str>) -> Option<String> {
        self.gate.as_ref()?.record_result(status, answer)
    }
    fn stand_down(&mut self, claims: &BTreeMap<String, u64>, reason: &str) {
        // A held start is not a failed start of its items.
        let held = ("capacity", backoff::redacted(reason));
        let end = Some(settle_deadline(claims.len()));
        backoff::abandon(&self.keeper, &self.state, claims, held, end);
    }
    fn abandon(&mut self, claims: &BTreeMap<String, u64>, reason: &str) {
        let failed = ("failure", backoff::redacted(reason));
        let end = Some(settle_deadline(claims.len()));
        backoff::abandon(&self.keeper, &self.state, claims, failed, end);
    }
    /// Reserve a review directory and its status file exclusively for one launch.
    fn allocate_status(&mut self, wanted: &str) -> Result<String, String> {
        let path = Path::new(wanted);
        let directory = path.parent().ok_or("status directory missing")?;
        let parent = directory.parent().ok_or("review directory missing")?;
        let name = path.file_name().ok_or("status filename missing")?;
        fs::create_dir_all(parent).map_err(|_| "cannot create review directory")?;
        for n in 0..64 {
            let attempt = if n == 0 {
                directory.to_path_buf()
            } else {
                PathBuf::from(format!("{}-{n}", directory.display()))
            };
            match fs::create_dir(&attempt) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("cannot create review directory".into()),
            }
            let candidate = attempt.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(_) => return Ok(candidate.to_string_lossy().into_owned()),
                Err(_) => return Err("cannot create status file".into()),
            }
        }
        Err("no free status file name".into())
    }
    fn rival(
        &mut self,
        key: &str,
        files: &[String],
        batch: &[String],
    ) -> Result<Option<String>, String> {
        if files.is_empty() {
            return Ok(None);
        }
        let snapshot =
            self.keeper
                .call_before("snapshot?fmt=json", None, Some(batch_call_deadline()))?;
        let now = chrono::Utc::now();
        let others = snapshot["items"]
            .as_array()
            .ok_or("snapshot missing items")?;
        for other in others {
            let Some(name) = other["key"].as_str() else {
                continue;
            };
            let lapsed = other["lease_until"]
                .as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .is_some_and(|at| at < now);
            let project = |k: &str| k.split_once(':').map(|(p, _)| p.to_owned());
            if project(name) != project(key)
                || name == key
                || batch.iter().any(|k| k == name)
                || other["state"] != "claimed"
                || lapsed
            {
                continue;
            }
            // A claim whose scope cannot be read is a rival: unknown files may overlap.
            let overlap = |paths: &[String]| {
                paths
                    .iter()
                    .any(|a| files.iter().any(|b| super::scope::overlaps(a, b)))
            };
            let note_conflict = decode_task(other).map_or(true, |task| overlap(&task.files));
            // A writer launched from a spec holds its entire write set, even if the keeper note predates it.
            let spec_conflict = match super::specs::write_set(&self.repo, name) {
                Ok(Some(paths)) => overlap(&paths),
                Ok(None) => false,
                Err(_) => true,
            };
            if note_conflict || spec_conflict {
                return Ok(Some(name.to_owned()));
            }
        }
        Ok(None)
    }
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, String> {
        self.start_with_ownership(card, brief, claims)
            .map_err(|(error, _)| error)
    }
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        // The reserved status file is given back only while no writer can have started: when
        // the spawner never ran here or under an earlier grant. Once it ran, a lost or malformed
        // receipt does not prove that no writer started, and a freed name could be reserved
        // again while that writer appends.
        let mut spawner_ran = false;
        // A reserved start needs its single dispatch grant before the subprocess may run.
        let status = card["writer_status_path"].as_str().unwrap_or_default();
        // The grant must arrive while a launch is still allowed.
        let cutoff = deadlines().map(|d| d.launch);
        let end = cutoff.map_or_else(batch_call_deadline, |at| batch_call_deadline().min(at));
        let result = backoff::dispatch(
            &self.keeper,
            &self.state,
            claims,
            status,
            Some(end),
            &mut spawner_ran,
        )
        .map_err(|error| {
            let late = cutoff.is_some_and(|at| Instant::now() >= at);
            if late && !receipts::refused_dispatch(&error) {
                io::ErrorKind::TimedOut.into()
            } else {
                error
            }
        })
        .and_then(|()| self.launch(card, brief, Start::Live(claims), &mut spawner_ran));
        if result.is_err() && !spawner_ran {
            if let Some(path) = card["writer_status_path"].as_str() {
                let _ = fs::remove_file(path);
                // No spawner ran: the hour and the token budget get the start back.
                if let Some(gate) = &self.gate {
                    gate.record_withdrawn(path);
                }
            }
        }
        match result {
            Ok(run) => {
                backoff::admitted(&self.state, claims, &run);
                Ok(run)
            }
            Err(error) => {
                let refused = receipts::definitive(&error);
                // Only a proven end settles the reservation; anything else stays unresolved.
                if refused || !spawner_ran {
                    let outcome = receipts::outcome(&error);
                    let end = Some(settle_deadline(claims.len()));
                    backoff::abandon(&self.keeper, &self.state, claims, outcome, end);
                }
                Err((command_error(error), spawner_ran && !refused))
            }
        }
    }
}
impl<T: Transport> Adapters<'_, T> {
    /// Adopt only a unique admission linked to the status file reserved for this launch.
    pub(super) fn listed_admission(&self, card: &Value) -> Option<Value> {
        let status_path = card["writer_status_path"].as_str()?;
        let members = receipts::roster(&card["item_keys"], &card["item_key"])?;
        let end = listing_deadline(Instant::now())?;
        let mut command = spawner_listing(self.env, &self.repo);
        let out = capture_output(command.arg("--local").stdin(Stdio::null()), Some(end)).ok()?;
        if !out.status.success() {
            return None;
        }
        let listing: Value = serde_json::from_slice(&out.stdout).ok()?;
        let mut matching = listing["runs"].as_array()?.iter().filter(|run| {
            run["overflow_remote"] != true
                && run["origin_receipt"] != true
                && receipts::bound(run, &members, Some(status_path), None)
                && receipts::admitted(run)
        });
        let run = matching.next()?;
        matching.next().is_none().then(|| run.clone())
    }

    /// Launch within the tick's budget and keep the claim association with its admitted run.
    fn launch(
        &self,
        card: &Value,
        brief: &str,
        mut start: Start<'_>,
        spawner_ran: &mut bool,
    ) -> io::Result<Value> {
        if deadlines().is_some_and(|d| Instant::now() >= d.launch) {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let dir = tempfile::Builder::new()
            .prefix("launch-")
            .tempdir_in(&self.state)
            .map_err(|_| io::Error::other("cannot create launch directory"))?;
        let card_path = dir.path().join("card.json");
        let prompt_path = dir.path().join("brief.md");
        let sent = match start {
            Start::Live(claims) => launch::launch_card(card, claims),
            Start::Pick(..) => card.clone(),
        };
        fs::write(&card_path, sent.to_string())
            .map_err(|_| io::Error::other("cannot write card"))?;
        fs::write(&prompt_path, brief).map_err(|_| io::Error::other("cannot write brief"))?;
        let mut cmd = python(self.env, &self.repo);
        if matches!(start, Start::Live(_)) {
            pin_local(&mut cmd, dir.path())?;
        }
        cmd.args([
            "-m",
            "plangraph.spawner.cli",
            "spawn",
            "--role",
            "implement",
            "--card",
        ])
        .arg(format!("@{}", card_path.display()))
        .arg("--prompt-file")
        .arg(prompt_path)
        .args(["--wait", "0"]);
        if let Some(leg) = card["feeder_writer_leg"].as_str() {
            cmd.args([
                "--leg",
                leg,
                "--leg-only",
                "--run-worktree",
                "--override-reason",
                "feeder writer order selected this admitted leg",
            ]);
        }
        pg_worker_core::priority::apply(&mut cmd, pg_worker_core::priority::Class::AGENT);
        // The dispatch grant above can take long: a stop switch set meanwhile still stops the
        // start, and so do readings that have grown too old.
        if let Some(reason) = self.gate.as_ref().and_then(live::Gate::stop_before_spawn) {
            return Err(io::Error::other(receipts::NotSent(reason)));
        }
        let window = deadlines().map(|d| {
            let cutoff = match start {
                Start::Live(_) => d.launch,
                Start::Pick(..) => d.work.min(d.launch),
            };
            (cutoff, d.launch)
        });
        if let Start::Pick(home, receipt) = &mut start {
            if pg_worker_core::host_launch::feeder_off(home) {
                return Err(io::Error::other(receipts::NotSent("kill_switch".into())));
            }
            if !self.time_left() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Saved::seal_dispatch(&self.state, receipt).map_err(io::Error::other)?;
            // The receipt lock and write can wait while the operator stops the feeder.
            if pg_worker_core::host_launch::feeder_off(home) {
                return Err(io::Error::other(receipts::NotSent("kill_switch".into())));
            }
            live::Setting::require_trial(home)
                .map_err(|reason| io::Error::other(receipts::NotSent(reason.into())))?;
        }
        let receipt = capture_until(cmd.stdin(Stdio::null()), window, spawner_ran, true, |out| {
            receipts::parse_launch(&out.stdout, out.status.code())
        });
        let Start::Live(claims) = start else {
            return receipt;
        };
        let mut run = match receipt {
            Ok(run) => run,
            Err(error) if *spawner_ran && !receipts::definitive(&error) => {
                self.listed_admission(card).ok_or(error)?
            }
            Err(error) => return Err(error),
        };
        if run["host"].as_str().is_none_or(str::is_empty) {
            run["host"] = json!(self.host);
        }
        if !run["started"].is_number() {
            run["started"] = json!(chrono::Utc::now().timestamp_millis() as f64 / 1000.0);
        }
        run["item_key"] = card["item_key"].clone();
        run["files"] = card["files"].clone();
        if card["item_keys"].is_array() {
            run["item_keys"] = card["item_keys"].clone();
        }
        if receipts::write_admission(&dir.path().join("receipt.json"), &run, claims).is_err() {
            run["feeder_warning"] = json!("receipt persistence failed; claim retained");
        }
        let _ = dir.keep();
        Ok(run)
    }
}
impl<T: Transport> Adapters<'_, T> {
    /// Send an explicitly authorized pick through the same spawn command as a live tick.
    pub(in crate::feeder) fn launch_pick(
        &self,
        home: &Path,
        card: &Value,
        pick: &mut Saved,
    ) -> Result<Value, PickFailure> {
        let mut sent = false;
        self.launch(
            card,
            &pick.input.brief,
            Start::Pick(home, &mut pick.receipt),
            &mut sent,
        )
        .map_err(|error| {
            if receipts::definitive(&error) {
                PickFailure::Refused(receipts::outcome(&error).1)
            } else if sent {
                PickFailure::Uncertain
            } else {
                PickFailure::Unsent(command_error(error))
            }
        })
    }

    /// Bind the batch registration pins to the current checkout and the named pick.
    pub(in crate::feeder) fn pick_card(&self, pick: &Saved) -> Result<Value, String> {
        use pg_worker_core::{lane_repo, workspace_resolver::git_command};
        let end = work_deadline();
        let git = |args: &[&str]| {
            let output = capture_output(git_command(&self.repo).args(args), end)
                .map_err(|_| "pick repository unavailable")?;
            if !output.status.success() {
                return Err("pick repository unavailable");
            }
            String::from_utf8(output.stdout)
                .map(|text| text.trim().to_owned())
                .map_err(|_| "pick repository unavailable")
        };
        let repository = &pick.receipt.common.repository;
        if lane_repo::destination_before(&self.repo, "origin", end)
            .map_err(|_| "pick repository unavailable")?
            .path
            != *repository
        {
            return Err("pick_digest_changed".into());
        }
        let origin = git(&["remote", "get-url", "origin"])?;
        validate_origin_address(&origin)?;
        let provider = |name| {
            self.env
                .get(name)
                .filter(|path| {
                    Path::new(path).is_absolute() && pg_worker_core::redact::redact(path) == **path
                })
                .ok_or("pick_batch_provider_unavailable")
        };
        if pick.input.card["run_kind"] != "native-codex" {
            return Err("pick_writer_has_no_claiming_launch_path".into());
        }
        let mut card = pick.input.card.clone();
        card.as_object_mut()
            .expect("stored pick card")
            .remove("batch_reason");
        card["item_keys"] = json!(pick.keys().collect::<Vec<_>>());
        card["batch_id"] = json!(pick.id());
        card["batch_steps"] = json!({
            "base": card["base_ref"],
            "batch_key": pick.id(),
            "repo": repository,
            "origin": origin,
            "writer_cap": card["writer_cap"],
            "ci_class_command": provider("PLANGRAPH_BATCH_CI_CLASS_COMMAND")?,
            "train_join_command": provider("PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND")?,
        });
        Ok(card)
    }
}

#[cfg(test)]
mod tests {
    use super::validate_origin_address;

    /// A local Git path can contain an at sign, including after a drive prefix.
    #[test]
    fn local_git_origins_allow_at_signs() {
        for origin in [
            "/tmp/fixture@local/demo/project",
            "./fixture@local/demo/project",
            "C://fixture@local/demo/project",
        ] {
            assert_eq!(validate_origin_address(origin), Ok(()), "{origin}");
        }
    }

    /// A URL-shaped origin with an invalid port is refused with or without a login.
    #[test]
    fn malformed_git_origin_urls_are_refused() {
        for origin in [
            "https://sample@example.invalid:65536/demo/project",
            "https://example.invalid:65536/demo/project",
        ] {
            assert_eq!(
                validate_origin_address(origin),
                Err("pick origin address is unreadable")
            );
        }
    }
}
