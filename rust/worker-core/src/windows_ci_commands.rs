//! Read the Windows cargo test steps from the candidate workflow for local replay.
use saphyr::{LoadableYamlNode, Yaml};
use std::io::Read;

/// Extract commands in workflow order. Older workflows had only the original Windows leg.
fn commands(source: &str) -> Result<Vec<Vec<String>>, String> {
    let docs =
        Yaml::load_from_str(source).map_err(|error| format!("cannot parse tests.yml: {error}"))?;
    let jobs = docs.first().and_then(|doc| doc.as_mapping_get("jobs"));
    let windows = jobs
        .and_then(|jobs| jobs.as_mapping_get("rust-windows"))
        .ok_or("tests.yml has no Windows job steps (rust-windows)")?;
    let core = jobs.and_then(|jobs| jobs.as_mapping_get("rust-windows-core"));
    let mut commands = Vec::new();
    for job in std::iter::once(windows).chain(core) {
        let steps = job
            .as_mapping_get("steps")
            .and_then(Yaml::as_sequence)
            .ok_or("tests.yml has no Windows job steps")?;
        let before = commands.len();
        for step in steps {
            if step.as_mapping().is_none() {
                return Err("invalid step in the Windows job of tests.yml".into());
            }
            let Some(run) = step.as_mapping_get("run") else {
                continue;
            };
            let run = run
                .as_str()
                .ok_or("invalid run step in the Windows job of tests.yml")?;
            for line in run
                .lines()
                .map(str::trim_start)
                .filter(|line| line.split_ascii_whitespace().take(2).eq(["cargo", "test"]))
            {
                let args = shlex::split(line)
                    .ok_or("invalid cargo test command in the Windows job of tests.yml")?;
                // The landing runner joins these arguments into PowerShell source.
                if args.iter().any(|arg| {
                    arg.is_empty()
                        || !arg.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || b"-._/\\:=,+".contains(&byte)
                        })
                }) {
                    return Err("unsafe Windows Cargo argument in tests.yml".into());
                }
                commands.push(args);
            }
        }
        if commands.len() == before {
            return Err("a Windows job of tests.yml selects zero tests".into());
        }
    }
    Ok(commands)
}

/// Read the workflow from stdin and print the required cargo command vectors as JSON.
pub fn run() -> Result<String, String> {
    let mut source = String::new();
    std::io::stdin()
        .read_to_string(&mut source)
        .map_err(|error| error.to_string())?;
    serde_json::to_string(&commands(&source)?).map_err(|error| error.to_string())
}
