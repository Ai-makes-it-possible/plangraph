use crate::feeder::{Env, SlowKeeper, Transport};
use serde_json::Value;
use std::io;

pub(crate) mod queue;

pub(crate) fn deliver_from_env(body: Value) -> Result<Value, String> {
    let env = crate::env::load(&crate::env::default_path()?, std::env::vars())?;
    SlowKeeper {
        env: &env,
        max_time_secs: 30,
    }
    .call("land", Some(body))
}

/// Send a landing journal request through the authenticated keeper transport.
pub fn run(env: &Env, args: &[String]) -> i32 {
    let started = std::time::Instant::now();
    let result = execute(env, args);
    if args.first().is_some_and(|c| c == "verify-hosts") {
        if let Some(home) = env
            .get("HOME")
            .cloned()
            .or_else(|| std::env::var("HOME").ok())
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        {
            let head = args.get(2).map(String::as_str).unwrap_or("");
            crate::land::deploy_telemetry::record_and_notify(
                &home,
                "landing-verify-hosts",
                "verify-hosts",
                "all",
                head,
                started,
                &result,
                |_| Some(1),
            );
        }
    }
    match result {
        Ok(row) => {
            println!("{row}");
            0
        }
        Err(error) => {
            eprintln!("landing: {error}");
            1
        }
    }
}

fn execute(env: &Env, args: &[String]) -> Result<Value, String> {
    let keeper = SlowKeeper {
        env,
        max_time_secs: 30,
    };
    match args {
        [command] if command == "journal" => {
            let body = queue::journal_body(io::stdin().lock())?;
            let answer = keeper.call("land", Some(body))?;
            if let Some(wait) = answer["waiting"].as_object() {
                return Err(format!(
                    "merge lock queued: position {}, first wait {}",
                    wait["position"], wait["first_wait"]
                ));
            }
            Ok(answer)
        }
        [command] if command == "journal-body" => queue::journal_body(io::stdin().lock()),
        [command] if command == "ready-lease" => queue::ready_lease(io::stdin().lock()),
        [command, repo] if command == "lock-waits" => keeper.call(
            "land",
            Some(serde_json::json!({"action":"lock-waits","repo":repo})),
        ),
        [command, rest @ ..] if command == "ci-import" => crate::landing_ci::import(&keeper, rest),
        [command, rest @ ..] if command == "verify-hosts" => crate::landing_hosts::run(env, rest),
        [command] if command == "host-agent" => crate::landing_hosts::agent(),
        [command, rest @ ..] if command == "report" => crate::landing_report::run(&keeper, rest),
        _ => Err("usage: plangraph landing journal|journal-body|ready-lease|lock-waits|ci-import|verify-hosts|host-agent|report".into()),
    }
}
