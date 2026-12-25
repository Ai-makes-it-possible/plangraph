//! Live-page ledger, CI witness checks, and independently retriable alerts.

use super::{sha, Config, Effects, BRANCH};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io, path::Path, sync::LazyLock};

/// The configured repository and the other name GitHub answers with.
#[derive(Serialize, Deserialize)]
pub(super) struct Renamed {
    pub setting: String,
    pub answered: String,
    #[serde(default)]
    pub alerted: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub green_sha: Option<String>,
    pub green_since: Option<f64>,
    pub alerted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followed_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind_since: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_incident: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository_renamed: Option<Renamed>,
    /// This follow got an answer under the configured repository name.
    #[serde(skip)]
    own_name_seen: bool,
}

impl State {
    /// Old state files use the same fields and may contain a floating-point timestamp.
    pub(super) fn load(path: &Path) -> Self {
        let value: Value = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let field = |name: &str| {
            value[name]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            green_sha: field("green_sha"),
            green_since: value["green_since"].as_f64(),
            alerted: field("alerted"),
            followed_head: field("followed_head"),
            behind_since: value["behind_since"].as_f64(),
            stuck_incident: field("stuck_incident"),
            stuck_command: field("stuck_command"),
            repository_renamed: Renamed::deserialize(&value["repository_renamed"]).ok(),
            own_name_seen: false,
        }
    }

    /// Publish the complete ledger under the caller's state lock.
    pub(super) fn save(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        crate::atomic::write(path, &serde_json::to_vec(self)?)
    }

    /// Start new alert windows only upon a change of green commit.
    pub(super) fn record(&mut self, commit: &str, now: f64) {
        if self.green_sha.as_deref() != Some(commit) {
            self.green_sha = Some(commit.to_owned());
            self.green_since = Some(now);
            self.alerted = None;
        } else if self.green_since.is_none_or(|since| since > now) {
            self.green_since = Some(now);
        }
    }

    /// Observe actual checkout progress independently of the verified green commit.
    fn observe_progress(&mut self, head: Option<&str>, stalled: bool, now: f64) {
        if let Some(head) = head {
            if self
                .followed_head
                .as_deref()
                .is_some_and(|previous| previous != head)
            {
                self.behind_since = None;
                self.stuck_incident = None;
                self.stuck_command = None;
            }
            self.followed_head = Some(head.to_owned());
        }
        if !stalled {
            self.behind_since = None;
            self.stuck_incident = None;
            self.stuck_command = None;
        } else if self.behind_since.is_none_or(|since| since > now) {
            self.behind_since = Some(now);
        }
    }
}

/// Accept a completed successful run from the pinned workflow on this exact upstream commit.
pub(super) fn green(cfg: &Config, commit: &str, data: &Value) -> bool {
    let prefix = format!("gh-readonly-queue/{BRANCH}/");
    data["workflow_runs"].as_array().is_some_and(|runs| {
        runs.iter().any(|run| {
            let branch = run["head_branch"].as_str().unwrap_or_default();
            let event_matches = match run["event"].as_str() {
                Some("merge_group") => branch
                    .strip_prefix(&prefix)
                    .is_some_and(|suffix| !suffix.is_empty()),
                Some("push") => branch == BRANCH,
                _ => false,
            };
            event_matches
                && run["status"] == "completed"
                && run["conclusion"] == "success"
                && run["head_sha"] == commit
                && run["head_repository"]["full_name"] == cfg.repo
                && run["path"]
                    .as_str()
                    .is_some_and(|path| path.split('@').next() == Some(cfg.workflow.as_str()))
        })
    })
}

/// Whether the commit is green, or the other repository name the answer carries. GitHub forwards
/// a renamed repository, so such an answer never attests the configured one.
fn attested(
    cfg: &Config,
    runner: &impl Effects,
    state: &mut State,
    commit: &str,
    token: &str,
) -> Result<bool, String> {
    let Some(data) = runner.runs(commit, token) else {
        return Ok(false);
    };
    let names = data["workflow_runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|run| run["repository"]["full_name"].as_str());
    for name in names {
        if name != cfg.repo {
            return Err(name.to_owned());
        }
        state.own_name_seen = true;
    }
    Ok(green(cfg, commit, &data))
}

/// Name both repositories in the result and the ledger, and alarm once until delivered.
fn renamed(
    cfg: &Config,
    runner: &impl Effects,
    state: &mut State,
    answered: String,
    tip: &str,
) -> Value {
    let setting = cfg.repo.clone();
    let alerted = state.repository_renamed.as_ref().is_some_and(|known| {
        known.alerted && known.setting == setting && known.answered == answered
    });
    let alerted = alerted
        || runner.alert(&format!(
            "plangraph live page: PLANGRAPH_REPO is {setting} but GitHub answers for {answered}; no commit counts as green until the setting names it"
        ));
    let mut result = outcome("failed", "repository_renamed", Some(tip));
    result["setting"] = json!(setting);
    result["answered"] = json!(answered);
    state.repository_renamed = Some(Renamed {
        setting,
        answered,
        alerted,
    });
    result
}

/// Keep the existing one-line follow response shape.
pub(super) fn outcome(action: &str, reason: &str, commit: Option<&str>) -> Value {
    json!({"action": action, "reason": reason, "sha": commit})
}

/// Follow the newest successful first-parent candidate using its exact SHA.
pub(super) fn follow(cfg: &Config, runner: &impl Effects, now: f64) -> io::Result<Value> {
    fs::create_dir_all(cfg.state.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let _lock = crate::atomic::lock(&cfg.state)?;
    let mut state = State::load(&cfg.state);
    let fetched = runner.git(&["fetch", "origin", BRANCH]).is_some();
    let tip = runner.git(&["rev-parse", &format!("origin/{BRANCH}")]);
    let current = runner.git(&["rev-parse", "HEAD"]);
    let tip = tip.as_deref().and_then(sha);
    let current = current.as_deref().and_then(sha);
    // Only a successful fresh comparison can establish that no upstream commits are waiting.
    let caught_up = fetched
        && current.zip(tip).is_some_and(|(head, tip)| {
            head == tip
                || runner
                    .git(&["merge-base", "--is-ancestor", tip, head])
                    .is_some()
        });
    state.observe_progress(current, !caught_up, now);
    let result = match (super::read_token(&cfg.token_file), fetched, current, tip) {
        (None, _, _, _) => outcome("kept", "no_token", None),
        (_, false, _, _) => outcome("kept", "fetch_failed", None),
        (Some(token), true, Some(current), Some(tip)) => {
            advance(cfg, runner, &mut state, current, tip, &token, now)?
        }
        _ => outcome("kept", "git_failed", None),
    };
    // One answer under another name outweighs every answer under the configured one.
    if state.own_name_seen && result["reason"] != "repository_renamed" {
        state.repository_renamed = None;
    }
    if result["action"] == "moved" {
        let head = result["sha"]
            .as_str()
            .expect("move reports its verified SHA");
        state.observe_progress(Some(head), tip != Some(head), now);
    } else {
        if result["reason"] == "git_failed" {
            state.observe_progress(current, true, now);
        }
        let head = state
            .followed_head
            .clone()
            .or_else(|| state.green_sha.clone())
            .unwrap_or_else(|| "an unknown head".into());
        alarm(cfg, runner, &mut state, &head, now)?;
    }
    state.save(&cfg.state)?;
    Ok(result)
}

/// Verify the candidate chain and attempt to move the checkout once.
fn advance(
    cfg: &Config,
    runner: &impl Effects,
    state: &mut State,
    current: &str,
    tip: &str,
    token: &str,
    now: f64,
) -> io::Result<Value> {
    if tip == current {
        return Ok(match attested(cfg, runner, state, current, token) {
            Ok(true) => {
                state.record(current, now);
                outcome("kept", "up_to_date", Some(current))
            }
            Ok(false) => outcome("kept", "up_to_date_not_green", Some(current)),
            Err(answered) => renamed(cfg, runner, state, answered, current),
        });
    }
    if runner
        .git(&["merge-base", "--is-ancestor", current, tip])
        .is_none()
    {
        return Ok(outcome("kept", "not_fast_forward", Some(tip)));
    }
    let Some(commits) = runner.git(&["rev-list", "--first-parent", "--max-count=20", tip]) else {
        return Ok(outcome("kept", "git_failed", None));
    };
    for commit in commits.lines().take(20) {
        let Some(commit) = sha(commit) else {
            return Ok(outcome("kept", "git_failed", None));
        };
        if commit == current && state.green_sha.as_deref() == Some(current) {
            break;
        }
        let green = match attested(cfg, runner, state, commit, token) {
            Ok(green) => green,
            Err(answered) => return Ok(renamed(cfg, runner, state, answered, tip)),
        };
        if !green {
            if commit == current {
                break;
            }
            continue;
        }
        if commit == current {
            state.record(current, now);
            break;
        }
        if runner
            .git(&["merge-base", "--is-ancestor", current, commit])
            .is_none()
        {
            break;
        }
        state.record(commit, now);
        state.save(&cfg.state)?;
        if runner.git(&["merge", "--ff-only", commit]).is_none() {
            return Ok(outcome("kept", "ff_failed", Some(commit)));
        }
        return Ok(outcome("moved", "ok", Some(commit)));
    }
    Ok(outcome("kept", "not_green", Some(tip)))
}

/// Record each alarm destination separately so a failed callback cannot duplicate the incident.
fn alarm(
    cfg: &Config,
    runner: &impl Effects,
    state: &mut State,
    current: &str,
    now: f64,
) -> io::Result<()> {
    let Some(since) = state.behind_since.filter(|since| now - since > 86_400.) else {
        return Ok(());
    };
    let message = format!("plangraph live page follow is stuck on {current} for more than 24 hours without a fresh caught-up comparison with origin/{BRANCH} (stall began at Unix time {since})");
    if state.stuck_incident.as_deref() != Some(current) && runner.incident(&message) {
        state.stuck_incident = Some(current.to_owned());
        state.save(&cfg.state)?;
    }
    if !cfg.alert_cmd.is_empty()
        && state.stuck_command.as_deref() != Some(current)
        && runner.alert(&message)
    {
        state.stuck_command = Some(current.to_owned());
        state.save(&cfg.state)?;
    }
    Ok(())
}

/// Read the build meta tag emitted by the renderer.
fn page_stamp(path: &Path) -> Option<String> {
    static TAG: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)<meta\b[^>]*>").unwrap());
    static NAME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)\sname\s*=\s*(?:"plangraph-build"|'plangraph-build'|plangraph-build)(?:[\s/>])"#,
        )
        .unwrap()
    });
    static CONTENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\scontent\s*=\s*(?:"([0-9a-f]{1,64})"|'([0-9a-f]{1,64})')"#)
            .unwrap()
    });
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    TAG.find_iter(&text).find_map(|tag| {
        if !NAME.is_match(tag.as_str()) {
            return None;
        }
        let captures = CONTENT.captures(tag.as_str())?;
        Some(
            captures
                .get(1)
                .or_else(|| captures.get(2))?
                .as_str()
                .to_owned(),
        )
    })
}

/// Audit the published page against the followed SHA and retain the stamp alert's rearm behavior.
pub(super) fn check(cfg: &Config, runner: &impl Effects, now: f64) -> io::Result<Value> {
    let page = page_stamp(&cfg.out.join("plan-cdn.html"));
    fs::create_dir_all(cfg.state.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let _lock = crate::atomic::lock(&cfg.state)?;
    let mut state = State::load(&cfg.state);
    let result =
        |status: &str, green: Option<&str>| json!({"status": status, "page": page, "green": green});
    let Some(green) = state.green_sha.clone() else {
        return Ok(result("no_green_known", None));
    };
    if page.as_ref().is_some_and(|stamp| green.starts_with(stamp)) {
        if state.alerted.take().is_some() {
            state.save(&cfg.state)?;
        }
        return Ok(result("ok", Some(&green)));
    }
    if state.green_since.is_none_or(|since| since > now) {
        state.green_since = Some(now);
        state.save(&cfg.state)?;
    }
    let elapsed = now - state.green_since.unwrap_or(now);
    if elapsed > cfg.grace && state.alerted.as_deref() != Some(green.as_str()) {
        let short = green.chars().take(10).collect::<String>();
        let message = format!(
            "plangraph page stale: page={} main-green={short} for {} min",
            page.as_deref().unwrap_or("none"),
            (elapsed / 60.) as u64
        );
        if runner.alert(&message) {
            state.alerted = Some(green.clone());
            state.save(&cfg.state)?;
            return Ok(result("alerted", Some(&green)));
        }
    }
    Ok(result("stale", Some(&green)))
}
