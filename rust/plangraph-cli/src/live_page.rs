//! Follow and audit the revision used by the live page.

#[path = "live_page/config.rs"]
mod config;
#[path = "live_page/export.rs"]
mod export;
#[path = "live_page/publish.rs"]
mod publish;
#[path = "live_page/state.rs"]
mod state;

pub(crate) use config::require;
use config::{read_token, Config};
use serde_json::{json, Value};
#[cfg(test)]
use state::green;
use state::{check, follow, outcome, State};
use std::{collections::BTreeMap, process::Command, time::SystemTime};

const STUCK_ITEM: &str = "plangraph:LE-LIVE-FOLLOW-GREEN-HEAD-STUCK";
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
        let endpoint = format!(
            "repos/{}/actions/runs?head_sha={sha}&per_page=100",
            self.cfg.repo
        );
        let mut cmd = Command::new("gh");
        cmd.args(["api", &endpoint]).env("GH_TOKEN", token);
        serde_json::from_str(&output(&mut cmd)?).ok()
    }

    /// Use the existing Keeper incident client, with the SHA as a stable deduplication marker.
    fn incident(&self, message: &str) -> bool {
        use crate::ci_watch::keeper::{http, SliceKeeper};

        let Ok(mut keeper) = http(self.env) else {
            return false;
        };
        let Ok(Some(item)) = keeper.show(STUCK_ITEM) else {
            return false;
        };
        let delivered = item["incidents"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["text"].as_str() == Some(message)));
        delivered || keeper.incident(STUCK_ITEM, message).is_ok()
    }

    /// Call the configured alert handler with the message as its last argument.
    fn alert(&self, message: &str) -> bool {
        let Some((program, args)) = self.cfg.alert_cmd.split_first() else {
            eprintln!("{message}");
            return true;
        };
        if invoke_alert(program, args, message) {
            true
        } else {
            eprintln!("{message}");
            false
        }
    }
}

/// Deliver one alert without forwarding handler output.
fn invoke_alert(program: &str, args: &[String], message: &str) -> bool {
    output(Command::new(program).args(args).arg(message)).is_some()
}

/// Return only stdout from a successful command. Child errors may contain credentials.
fn output(cmd: &mut Command) -> Option<String> {
    let result = cmd.output().ok()?;
    if !result.status.success() {
        return None;
    }
    String::from_utf8(result.stdout).ok()
}

/// Check the shape of the Git object ID before passing it to another command.
fn sha(value: &str) -> Option<&str> {
    let value = value.trim();
    (matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(value)
}

/// Dispatch the live page operations with one result line for each audit.
pub fn run(args: &[String]) -> i32 {
    if let [verb, program, rest @ .., message] = args {
        if verb == "alert" {
            return i32::from(!invoke_alert(program, rest, message));
        }
    }
    let command = match args {
        [command, flag, _] if command == "publish" && flag == "--page" => command.as_str(),
        [command] if matches!(command.as_str(), "follow" | "check" | "export") => command.as_str(),
        _ => {
            eprintln!("plangraph live-page follow|check|export|publish --page FILE");
            return 2;
        }
    };
    let env = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let cfg = match Config::read(&env) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprintln!("live-page: {error}");
            return 2;
        }
    };
    if command == "publish" {
        return match publish::publish(
            &cfg,
            std::path::Path::new(&args[2]),
            env.get("PLANGRAPH_LOCAL_LIBS")
                .is_some_and(|value| value == "1"),
        ) {
            Ok(warning) => {
                if let Some(warning) = warning {
                    eprintln!("live-page: warning: {warning}");
                }
                0
            }
            Err(error) => {
                eprintln!("live-page: publish failed: {error}");
                1
            }
        };
    }
    let runner = Process {
        cfg: &cfg,
        env: &env,
    };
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
        follow(&cfg, &runner, now).unwrap_or_else(|_| outcome("kept", "error", None))
    } else {
        check(&cfg, &runner, now).unwrap_or_else(|_| json!({"status": "error"}))
    };
    println!("{result}");
    0
}

#[cfg(test)]
#[path = "live_page/tests.rs"]
mod tests;
