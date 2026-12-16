//! Run the Cargo commands selected for one hosted CI job.
use std::io;
use std::process::Command;

use super::command::Args;

/// Run the family of Cargo commands owned by a given workflow job.
pub(super) fn run(argv: &[String]) -> Result<bool, String> {
    let args = Args::parse(argv, &[], &["family"])?;
    let family = args.required("family")?;
    if !["workspace", "worker", "spike", "windows"].contains(&family) {
        return Err(format!("unknown Rust job family: {family}"));
    }
    let commands: Vec<Vec<String>> =
        serde_json::from_reader(io::stdin().lock()).map_err(|e| e.to_string())?;
    let mut failed = false;
    for argv in commands {
        let (exe, args) = argv.split_first().ok_or("empty Cargo command")?;
        if exe != "cargo" {
            return Err("expected a Cargo command".into());
        }
        let kind = if args.windows(2).any(|pair| pair == ["--bin", "ci-temporal"]) {
            "worker"
        } else if args.iter().any(|arg| arg.starts_with("rust/spikes/")) {
            "spike"
        } else {
            "workspace"
        };
        if kind == family
            || (family == "windows"
                && kind == "workspace"
                && args.windows(2).any(|pair| {
                    pair[0] == "-p" && matches!(pair[1].as_str(), "pg-spawnd" | "pg-worker-core")
                }))
        {
            failed |= !Command::new(exe)
                .args(args)
                .status()
                .map_err(|e| e.to_string())?
                .success();
        }
    }
    Ok(failed)
}
