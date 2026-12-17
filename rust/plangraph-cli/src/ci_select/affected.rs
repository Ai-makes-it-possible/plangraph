//! Run the Cargo commands selected for one hosted CI job.
use std::io;
use std::process::Command;

use super::args::Args;

/// Run the family of Cargo commands owned by a given workflow job.
pub(super) fn run(argv: &[String]) -> Result<bool, String> {
    run_with(argv, io::stdin().lock(), |command| {
        command.status().map(|status| status.success())
    })
}

/// Run selected commands from a serialized plan with the supplied process launcher.
fn run_with(
    argv: &[String],
    input: impl io::Read,
    mut launch: impl FnMut(&mut Command) -> io::Result<bool>,
) -> Result<bool, String> {
    let args = Args::parse(argv, &[], &["family"])?;
    let family = args.required("family")?;
    if !["workspace", "worker", "spike", "windows"].contains(&family) {
        return Err(format!("unknown Rust job family: {family}"));
    }
    let commands: Vec<Vec<String>> = serde_json::from_reader(input).map_err(|e| e.to_string())?;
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
            failed |= !launch(Command::new(exe).args(args)).map_err(|e| e.to_string())?;
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve job family precedence, exact option pairs and failures across commands.
    #[test]
    fn ci_select_run_affected_rust_job_families() {
        let plan = [
            vec!["cargo", "fmt", "--check"],
            vec!["cargo", "test", "-p", "pg-spawnd"],
            vec!["cargo", "test", "-p", "pg-worker-core"],
            vec!["cargo", "test", "--test", "pg-spawnd"],
            vec!["cargo", "test", "--test", "ci-temporal"],
            vec![
                "cargo",
                "run",
                "--bin",
                "ci-temporal",
                "--",
                "-p",
                "pg-spawnd",
            ],
            vec![
                "cargo",
                "test",
                "--manifest-path",
                "rust/spikes/demo/Cargo.toml",
                "-p",
                "pg-worker-core",
            ],
        ];
        let input = serde_json::to_vec(&plan).unwrap();
        for (family, indices) in [
            ("workspace", &[0, 1, 2, 3, 4][..]),
            ("worker", &[5][..]),
            ("spike", &[6][..]),
            ("windows", &[1, 2][..]),
        ] {
            let mut seen = Vec::new();
            let failed = run_with(
                &["--family".into(), family.into()],
                input.as_slice(),
                |command| {
                    let args: Vec<_> = command
                        .get_args()
                        .map(|value| value.to_str().unwrap().to_owned())
                        .collect();
                    assert_eq!(command.get_program(), "cargo");
                    seen.push(args);
                    Ok(seen.len() != 1)
                },
            )
            .unwrap();
            assert!(failed, "{family}");
            let expected: Vec<_> = indices.iter().map(|&index| &plan[index][1..]).collect();
            assert_eq!(seen, expected, "{family}");
        }
    }
}
