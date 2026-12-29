//! Follow and audit the revision used by the live page.

#[path = "live_page/config.rs"]
mod config;
#[cfg(unix)]
mod connected;
#[path = "live_page/export.rs"]
mod export;
#[path = "live_page/publish.rs"]
mod publish;
#[path = "live_page/state.rs"]
mod state;
#[cfg(unix)]
#[path = "live_page/web.rs"]
mod web;
#[cfg(unix)]
#[path = "live_page/web_alerts.rs"]
mod web_alerts;
#[cfg(unix)]
#[path = "live_page/web_batches.rs"]
mod web_batches;
#[cfg(unix)]
#[path = "live_page/web_build.rs"]
mod web_build;
#[cfg(unix)]
#[path = "live_page/web_check.rs"]
mod web_check;
#[cfg(unix)]
#[path = "live_page/web_deployment.rs"]
mod web_deployment;
#[cfg(unix)]
#[path = "live_page/web_history.rs"]
mod web_history;
#[cfg(unix)]
#[path = "live_page/web_readers.rs"]
mod web_readers;
#[cfg(unix)]
#[path = "live_page/web_release.rs"]
mod web_release;
#[cfg(unix)]
#[path = "live_page/web_source.rs"]
mod web_source;
#[cfg(unix)]
#[path = "live_page/web_stamp.rs"]
mod web_stamp;
#[cfg(unix)]
#[path = "live_page/web_telemetry.rs"]
mod web_telemetry;

pub(crate) use config::require;
use config::{read_token, Config};
use serde_json::{json, Value};
#[cfg(test)]
use state::green;
use state::{check, follow, outcome, State};
use std::{
    collections::BTreeMap,
    io::Read,
    process::Command,
    time::{Duration, SystemTime},
};
#[cfg(unix)]
pub(crate) use web_build::ui_check::run as ui_check;

/// The interface is checked only in a bubblewrap jail, so without unix there is no check.
#[cfg(not(unix))]
pub(crate) fn ui_check(_: &[String]) -> i32 {
    eprintln!("ui-check: its bubblewrap jail needs Linux, so nothing was checked");
    1
}

pub(crate) const STUCK_ITEM: &str = "plangraph:PH-UI-STABLE";
const BRANCH: &str = "main";

/// External effects for one live-page invocation.
trait Effects {
    fn git(&self, args: &[&str]) -> Option<String>;
    fn runs(&self, sha: &str, token: &str) -> Option<Value>;
    fn incident(&self, message: &str) -> bool;
    fn alert(&self, message: &str) -> bool;
}

struct Process<'a> {
    cfg: &'a Config,
    env: &'a BTreeMap<String, String>,
}

impl Effects for Process<'_> {
    /// Resolve Git state and move only to the previously checked SHA.
    fn git(&self, args: &[&str]) -> Option<String> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.cfg.tree).args(args);
        output(&mut cmd)
    }

    /// Fetch one page of runs and suppress all subprocess diagnostics.
    fn runs(&self, sha: &str, token: &str) -> Option<Value> {
        serde_json::from_str(&output(&mut runs_command(&self.cfg.repo, sha, token))?).ok()
    }

    /// Use the existing Keeper incident client, with the SHA as a stable deduplication marker.
    fn incident(&self, message: &str) -> bool {
        let item = self
            .env
            .get("PLANGRAPH_ALARM_ITEM")
            .filter(|key| !key.is_empty())
            .map_or(STUCK_ITEM, String::as_str);
        match deliver_incident(self.env, item, message) {
            Ok(()) => {
                self.report("keeper-incident", None);
                true
            }
            Err(reason) => {
                eprintln!("live-page: {reason}; {message}");
                self.report("keeper-incident", Some(message));
                false
            }
        }
    }

    /// Call the configured alert handler with the message as its last argument.
    fn alert(&self, message: &str) -> bool {
        let Some((program, args)) = self.cfg.alert_cmd.split_first() else {
            eprintln!("{message}");
            self.report("alarm-command", Some(message));
            return true;
        };
        if invoke_alert(program, args, message) {
            self.report("alarm-command", None);
            true
        } else {
            eprintln!("live-page: alert command failed; {message}");
            self.report("alarm-command", Some(message));
            false
        }
    }
}

impl Process<'_> {
    /// Keep an alarm that reached nobody in the attended inbox; a delivered one closes that row.
    fn report(&self, destination: &str, undelivered: Option<&str>) {
        let home = ["HOME", "USERPROFILE"]
            .into_iter()
            .find_map(|name| self.env.get(name).filter(|home| !home.is_empty()));
        let written = home.ok_or("HOME is not set".to_owned()).and_then(|home| {
            crate::oversight::live_page_alarm(home.as_ref(), self.env, destination, undelivered)
        });
        if let Err(error) = written {
            let lost = if undelivered.is_some() {
                "the alarm is not in the oversight inbox either"
            } else {
                "the oversight inbox may still show this alarm as undelivered"
            };
            eprintln!("live-page: {lost}: {error}");
        }
    }
}

/// Build the pinned API request without adding credentials to its argument list.
fn runs_command(repo: &str, sha: &str, token: &str) -> Command {
    let mut command = Command::new("gh");
    command
        .args([
            "api",
            &format!("repos/{repo}/actions/runs?head_sha={sha}&per_page=100"),
        ])
        .env_remove("GITHUB_TOKEN")
        .env("GH_TOKEN", token);
    command
}

/// Deliver an incident through the shared client and discard untrusted response text.
fn deliver_incident(
    env: &BTreeMap<String, String>,
    key: &str,
    message: &str,
) -> Result<(), String> {
    deliver_incident_to_target(env, key, message, false)
}

/// Report to an open owner or request a regression against a completed pipeline item.
fn deliver_incident_to_target(
    env: &BTreeMap<String, String>,
    key: &str,
    message: &str,
    allow_regression: bool,
) -> Result<(), String> {
    use crate::ci_watch::keeper::{http, SliceKeeper};
    let mut keeper = http(env)?;
    let item = keeper.show(key)?.ok_or("keeper alarm item was not found")?;
    deliver_to_item(&item, message, allow_regression, || {
        keeper.incident(key, message)
    })
}

/// Keep the existing live-page alarm on open items and permit pipeline regressions.
fn deliver_to_item(
    item: &Value,
    message: &str,
    allow_regression: bool,
    send: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let delivered = item["incidents"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["text"].as_str() == Some(message)));
    if delivered {
        return Ok(());
    }
    if item["state"] == "cancelled" || item["state"] == "done" && !allow_regression {
        return Err("keeper alarm item is closed".into());
    }
    send().map_err(|_| "keeper rejected or could not confirm the incident".into())
}

/// Deadline inherited from the live-page deployment contract.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// Deliver one alert without forwarding handler output.
fn invoke_alert(program: &str, args: &[String], message: &str) -> bool {
    output(Command::new(program).args(args).arg(message)).is_some()
}

/// Return only stdout from a successful command. Child errors may contain credentials.
fn output(cmd: &mut Command) -> Option<String> {
    bounded_output(cmd, COMMAND_TIMEOUT)
}

/// Capture output in a private file so inherited child handles cannot keep the parent waiting.
fn bounded_output(cmd: &mut Command, timeout: Duration) -> Option<String> {
    let mut text = String::new();
    pg_worker_core::host_command::output_file(cmd, timeout, |mut file| {
        file.read_to_string(&mut text).map(|_| ())
    })
    .ok()?;
    Some(text)
}

/// Check the shape of the Git object ID before passing it to another command.
fn sha(value: &str) -> Option<&str> {
    let value = value.trim();
    (matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(value)
}

/// Dispatch the live page operations with one result line for each audit.
pub fn run(args: &[String]) -> i32 {
    #[cfg(unix)]
    if let [verb, rest @ ..] = args {
        if verb == "connected" {
            return connected::run(rest);
        }
    }
    if let [verb, program, rest @ .., message] = args {
        if verb == "alert" {
            return i32::from(!invoke_alert(program, rest, message));
        }
    }
    let command = match args {
        #[cfg(unix)]
        [command] if command == "publish-settings" => command.as_str(),
        [command, flag, _] if command == "publish" && flag == "--page" => command.as_str(),
        [command] if matches!(command.as_str(), "follow" | "check" | "export") => command.as_str(),
        _ => {
            eprintln!(
                "plangraph live-page follow|check|export|publish --page FILE|connected URL COMMIT"
            );
            return 2;
        }
    };
    let env: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    #[cfg(unix)]
    if command == "publish" {
        let withdraw = || {
            if let Some(out) = env.get("PLANGRAPH_OUT").filter(|out| !out.is_empty()) {
                if let Err(error) = web::withdraw(std::path::Path::new(out), &env) {
                    eprintln!("live-page: warning: kept settings were not withdrawn: {error}");
                }
            }
        };
        withdraw();
        let code = run_command(command, args, &env);
        if code != 0 {
            // The word list may have disappeared while the failing step was in progress.
            withdraw();
        }
        return code;
    }
    run_command(command, args, &env)
}

/// Run the selected operation with the service environment captured at entry.
fn run_command(command: &str, args: &[String], env: &BTreeMap<String, String>) -> i32 {
    let cfg = match Config::read(env) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprintln!("live-page: {error}");
            return 2;
        }
    };
    let runner = Process { cfg: &cfg, env };
    #[cfg(unix)]
    if command == "publish-settings" {
        return match web::sync_settings(&cfg, env) {
            web::SettingsPublication::Active(Ok(statuses)) => {
                println!("{statuses}");
                i32::from(statuses.as_object().is_some_and(|rows| {
                    rows.values()
                        .any(|row| row["state"] == "unknown" || row["state"] == "refused")
                }))
            }
            web::SettingsPublication::Disabled { reason, .. }
            | web::SettingsPublication::Active(Err(
                crate::fleet_msg::Failure::Refused(reason)
                | crate::fleet_msg::Failure::Transport(reason),
            )) => {
                eprintln!("settings publisher: {reason}");
                1
            }
        };
    }
    if command == "publish" {
        #[cfg(unix)]
        let web = match web::Web::read(env) {
            Ok(web) => web,
            Err(error) => {
                eprintln!("live-page: {error}");
                return 2;
            }
        };
        let page = std::path::Path::new(&args[2]);
        let local = env
            .get("PLANGRAPH_LOCAL_LIBS")
            .is_some_and(|value| value == "1");
        match publish::publish(&cfg, page, local) {
            Ok(Some(warning)) => eprintln!("live-page: warning: {warning}"),
            Ok(None) => (),
            Err(error) => {
                eprintln!("live-page: publish failed: {error}");
                return 1;
            }
        }
        // The release folder comes second: its faults leave plan-cdn.html published.
        #[cfg(unix)]
        return web::publish(&cfg, &web, page, &|message| runner.alert(message));
        #[cfg(not(unix))]
        return 0;
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0., |d| d.as_secs_f64());
    if command == "export" {
        return match export::tree(&cfg, &runner) {
            Ok(commit) => {
                println!("{}", &commit[..10]);
                0
            }
            Err(commit) => {
                eprintln!("{}", json!({"status": "unverified", "sha": commit}));
                3
            }
        };
    }
    let result = if command == "follow" {
        follow(&cfg, &runner, now)
    } else {
        check(&cfg, &runner, now)
    };
    let result = result.unwrap_or_else(|error| {
        eprintln!(
            "live-page: {command} state operation failed ({:?})",
            error.kind()
        );
        if command == "follow" {
            outcome("kept", "error", None)
        } else {
            json!({"status": "error"})
        }
    });
    println!("{result}");
    0
}

#[cfg(test)]
#[path = "live_page/tests.rs"]
mod tests;
