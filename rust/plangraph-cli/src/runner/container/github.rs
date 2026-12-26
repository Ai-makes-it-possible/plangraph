use super::CONTROL_TIMEOUT;
use pg_worker_core::host_command;
use serde::Deserialize;
use std::{num::NonZeroU64, process::Command};

pub(super) struct Repository<'a>(pub &'a str);

#[derive(Deserialize)]
struct Policy {
    full_name: String,
    private: bool,
    visibility: String,
    allow_forking: Option<bool>,
    forks_count: Option<u64>,
}

#[derive(Deserialize)]
struct Runner {
    id: NonZeroU64,
    name: String,
}

#[derive(Deserialize)]
struct Registration {
    runner: Runner,
    encoded_jit_config: String,
}

impl Repository<'_> {
    /// Refuse any repository that is not verified private and closed to forks.
    pub(super) fn verify(&self) -> Result<(), &'static str> {
        let unavailable = "cannot verify repository privacy and fork policy through GitHub";
        let output = host_command::output(api().arg(format!("repos/{}", self.0)), CONTROL_TIMEOUT)
            .map_err(|_| unavailable)?;
        let policy: Policy = serde_json::from_slice(&output).map_err(|_| unavailable)?;
        if !policy.full_name.eq_ignore_ascii_case(self.0) {
            return Err("GitHub repository response names a different repository");
        }
        if !policy.private || policy.visibility != "private" {
            return Err("repository must be private");
        }
        if policy.allow_forking == Some(true) || policy.forks_count.is_some_and(|count| count != 0)
        {
            return Err("repository must disallow forking and have no existing forks");
        }
        if policy.allow_forking != Some(false) || policy.forks_count != Some(0) {
            return Err(unavailable);
        }
        Ok(())
    }

    /// Request one label and retain only the ID and payload for this attempt.
    pub(super) fn register(
        &self,
        name: &str,
        label: &str,
    ) -> Result<(NonZeroU64, String), &'static str> {
        let failure = "GitHub JIT registration failed";
        let endpoint = format!("repos/{}/actions/runners/generate-jitconfig", self.0);
        let output = host_command::output(
            api().args([
                "--method",
                "POST",
                &endpoint,
                "--raw-field",
                &format!("name={name}"),
                "--field",
                "runner_group_id=1",
                "--raw-field",
                &format!("labels[]={label}"),
            ]),
            CONTROL_TIMEOUT,
        )
        .map_err(|_| failure)?;
        let registration: Registration = serde_json::from_slice(&output).map_err(|_| failure)?;
        if registration.runner.name != name
            || registration.encoded_jit_config.is_empty()
            || registration.encoded_jit_config.contains('\0')
        {
            return Err(failure);
        }
        Ok((registration.runner.id, registration.encoded_jit_config))
    }

    /// Reconcile a POST whose response was lost using only our unique registration name.
    fn find(&self, name: &str) -> Result<Option<NonZeroU64>, &'static str> {
        let failure = "find this process's GitHub runner registration";
        let output = host_command::output(
            api().args([
                &format!("repos/{}/actions/runners?per_page=100", self.0),
                "--paginate",
                "--jq",
                &format!(".runners[] | select(.name == \"{name}\") | .id"),
            ]),
            CONTROL_TIMEOUT,
        )
        .map_err(|_| failure)?;
        let ids = std::str::from_utf8(&output).map_err(|_| failure)?.trim();
        if ids.is_empty() {
            Ok(None)
        } else {
            ids.parse().map(Some).map_err(|_| failure)
        }
    }

    /// Delete only this registration. GitHub may already have removed a completed runner.
    pub(super) fn remove(&self, name: &str, id: Option<NonZeroU64>) -> Result<(), &'static str> {
        let Some(id) = (match id {
            Some(id) => Some(id),
            None => self.find(name)?,
        }) else {
            return Ok(());
        };
        let failure = "delete this process's GitHub runner registration";
        let output = host_command::capture(
            api().args([
                "--method",
                "DELETE",
                "--include",
                &format!("repos/{}/actions/runners/{id}", self.0),
            ]),
            CONTROL_TIMEOUT,
        )
        .map_err(|_| failure)?;
        let status = output
            .stdout
            .split(|&b| b == b'\n')
            .next()
            .unwrap_or_default();
        let status = std::str::from_utf8(status).unwrap_or_default();
        let mut status = status.split_ascii_whitespace();
        match (status.next(), status.next(), output.status.success()) {
            (Some(protocol), Some("204"), true) if protocol.starts_with("HTTP/") => Ok(()),
            (Some(protocol), Some("404"), _) if protocol.starts_with("HTTP/") => {
                // GitHub can return 404 for revoked access as well as a removed runner.
                if self.find(name)?.is_none() {
                    Ok(())
                } else {
                    Err(failure)
                }
            }
            _ => Err(failure),
        }
    }
}

/// Use the host GitHub login without exposing raw API responses or enabling debug logs.
fn api() -> Command {
    let mut command = Command::new("gh");
    command
        .args(["api", "--hostname", "github.com"])
        .env_remove("GH_DEBUG")
        .env_remove("ACTIONS_RUNNER_INPUT_JITCONFIG")
        .env("GH_PROMPT_DISABLED", "1");
    command
}
