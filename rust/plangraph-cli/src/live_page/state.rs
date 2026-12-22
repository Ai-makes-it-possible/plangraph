//! Live-page ledger, CI witness checks, and independently retriable alerts.

use super::{sha, Config, Effects, BRANCH};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io, path::Path, sync::LazyLock};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub green_sha: Option<String>,
    pub green_since: Option<f64>,
    pub alerted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_incident: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_command: Option<String>,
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
            stuck_incident: field("stuck_incident"),
            stuck_command: field("stuck_command"),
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
            *self = Self {
                green_sha: Some(commit.to_owned()),
                green_since: Some(now),
                ..Self::default()
            };
        } else if self.green_since.is_none_or(|since| since > now) {
            self.green_since = Some(now);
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

/// Keep the existing one-line follow response shape.
pub(super) fn outcome(action: &str, reason: &str, commit: Option<&str>) -> Value {
    json!({"action": action, "reason": reason, "sha": commit})
}

/// Follow the newest successful first-parent candidate using its exact SHA.
pub(super) fn follow(cfg: &Config, runner: &impl Effects, now: f64) -> io::Result<Value> {
    let Some(token) = super::read_token(&cfg.token_file) else {
        return Ok(outcome("kept", "no_token", None));
    };
    fs::create_dir_all(cfg.state.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let _lock = crate::atomic::lock(&cfg.state)?;
    if runner.git(&["fetch", "origin", BRANCH]).is_none() {
        return Ok(outcome("kept", "fetch_failed", None));
    }
    let tip = runner.git(&["rev-parse", &format!("origin/{BRANCH}")]);
    let current = runner.git(&["rev-parse", "HEAD"]);
    let (Some(tip), Some(current)) = (
        tip.as_deref().and_then(sha),
        current.as_deref().and_then(sha),
    ) else {
        return Ok(outcome("kept", "git_failed", None));
    };
    let mut state = State::load(&cfg.state);
    if tip == current {
        if runner
            .runs(current, &token)
            .is_some_and(|runs| green(cfg, current, &runs))
        {
            state.record(current, now);
            state.save(&cfg.state)?;
            return Ok(outcome("kept", "up_to_date", Some(current)));
        }
        return Ok(outcome("kept", "up_to_date_not_green", Some(current)));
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
        if !runner
            .runs(commit, &token)
            .is_some_and(|runs| green(cfg, commit, &runs))
        {
            if commit == current {
                break;
            }
            continue;
        }
        if commit == current {
            state.record(current, now);
            state.save(&cfg.state)?;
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
    if state.green_sha.as_deref() == Some(current) {
        alarm(cfg, runner, &mut state, current, now)?;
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
    if !state.green_since.is_some_and(|since| now - since > 86_400.) {
        return Ok(());
    }
    let message = format!("plangraph live page follow is stuck on {current} for more than 24 hours while origin/{BRANCH} is ahead");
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
