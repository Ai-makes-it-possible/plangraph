//! Run the replay deck: `plangraph-replay --arm A --arm B`. The spawner and keeper are reached
//! through a harness program; the attempt row comes from `pg-spawnd project-spawn-attempt`.
use plangraph_cli::replay_deck::{
    canary, replay, report, resolve, Arm, Deck, Harness, Unprojectable,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Output, Stdio},
};

const USAGE: &str = "usage: plangraph-replay --arm NAME --arm NAME --arms FILE --state DIR \
--harness PROGRAM [--deck FILE] [--repo DIR] [--heldout FILE] [--dry-run | --canary]";

#[derive(Debug, Default)]
struct Options {
    arms: Vec<String>,
    arm_file: PathBuf,
    state: PathBuf,
    harness: Option<PathBuf>,
    deck: PathBuf,
    repo: PathBuf,
    heldout: Option<PathBuf>,
    dry_run: bool,
    canary: bool,
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options {
        deck: "configuration/replay-deck.toml".into(),
        repo: ".".into(),
        ..Options::default()
    };
    let mut rest = arguments.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--dry-run" => options.dry_run = true,
            "--canary" => options.canary = true,
            name => {
                let value = rest.next().ok_or(USAGE)?;
                match name {
                    "--arm" => options.arms.push(value.clone()),
                    "--arms" => options.arm_file = value.into(),
                    "--state" => options.state = value.into(),
                    "--harness" => options.harness = Some(value.into()),
                    "--deck" => options.deck = value.into(),
                    "--repo" => options.repo = value.into(),
                    "--heldout" => options.heldout = Some(value.into()),
                    _ => return Err(USAGE.into()),
                }
            }
        }
    }
    let paired = options.arms.len() == 2 && options.arms[0] != options.arms[1];
    let arms = paired && !options.arm_file.as_os_str().is_empty();
    let state = !options.state.as_os_str().is_empty();
    let complete = match (options.dry_run, options.canary) {
        (true, false) => arms,
        (false, true) => state,
        (false, false) => arms && state && options.harness.is_some(),
        (true, true) => false,
    };
    if complete {
        Ok(options)
    } else {
        Err(USAGE.into())
    }
}

/// Run a program with one JSON value on stdin.
fn exchange(program: &Path, args: &[&str], input: &Value) -> Result<Output, String> {
    let name = program.display();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| format!("cannot execute {name}"))?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(input.to_string().as_bytes())
        .map_err(|_| format!("cannot write to {name}"))?;
    child
        .wait_with_output()
        .map_err(|_| format!("cannot read {name}"))
}

fn answer(output: Output, what: &str) -> Result<Value, String> {
    if !output.status.success() {
        return Err(format!("{what} failed"));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| format!("{what} printed no JSON"))
}

/// `PROGRAM has-card|lookup|spawn|record`, each with JSON on stdin and stdout.
struct Program(PathBuf);

impl Program {
    fn call(&self, verb: &str, input: Value) -> Result<Value, String> {
        answer(exchange(&self.0, &[verb], &input)?, verb)
    }
}

impl Harness for Program {
    fn has_card(&mut self, key: &str) -> Result<bool, String> {
        Ok(self.call("has-card", json!({"key": key}))? == true)
    }
    fn lookup(&mut self, launch: &str) -> Result<Option<Value>, String> {
        let run = self.call("lookup", json!({"launch_id": launch}))?;
        Ok(Some(run).filter(|run| !run.is_null()))
    }
    fn spawn(&mut self, request: &Value) -> Result<Value, String> {
        self.call("spawn", request.clone())
    }
    fn project(&mut self, run: &Value) -> Result<Option<Value>, Unprojectable> {
        // Exit 3 is the spawner's "this record can never be projected"; other failures retry.
        let output = exchange(Path::new("pg-spawnd"), &["project-spawn-attempt"], run);
        let attempt = output.and_then(|output| match output.status.code() {
            Some(3) => Ok(Err(Unprojectable("pg-spawnd refused the record".into()))),
            _ => answer(output, "project-spawn-attempt").map(Ok),
        });
        match attempt {
            Ok(attempt) => attempt.map(|row| Some(row).filter(|row| !row.is_null())),
            Err(reason) => {
                eprintln!("{reason}");
                Ok(None)
            }
        }
    }
    fn record(&mut self, attempt: &Value) -> Result<(), String> {
        self.call("record", attempt.clone()).map(|_| ())
    }
}

/// The card check as the card writes it, a shell command in the checkout.
fn check(command: &str, checkout: &Path) -> bool {
    Command::new("sh")
        .args(["-c", command])
        .current_dir(checkout)
        .status()
        .is_ok_and(|status| status.success())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arms {
    arm: Vec<Arm>,
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|_| format!("cannot read {}", path.display()))
}

fn run(options: Options) -> Result<bool, String> {
    let deck = Deck::parse(&read(&options.deck)?)?;
    let heldout: BTreeMap<String, String> = match &options.heldout {
        Some(path) => toml::from_str(&read(path)?).map_err(|_| "unreadable held-out file")?,
        None => BTreeMap::new(),
    };
    let rows = resolve(&deck, &options.repo, &heldout)
        .map_err(|refused| format!("deck refused: {}", refused.join(", ")))?;
    if options.canary {
        let missed = canary(&rows, &options.repo, &options.state, &mut check)?;
        println!("{}", json!({"rows": rows.len(), "missed_canaries": missed}));
        return Ok(missed.is_empty());
    }
    let file: Arms =
        toml::from_str(&read(&options.arm_file)?).map_err(|error| format!("arms file: {error}"))?;
    let arms: Vec<Arm> = options
        .arms
        .iter()
        .map(|name| {
            file.arm
                .iter()
                .find(|arm| &arm.name == name)
                .cloned()
                .ok_or(format!("the arms file has no arm {name}"))
        })
        .collect::<Result<_, _>>()?;
    if options.dry_run {
        let holdout = rows.iter().filter(|row| row.row.holdout).count();
        println!(
            "{}",
            json!({"revision": deck.revision, "rows": rows.len(), "holdout": holdout,
                   "arms": options.arms, "launches": rows.len() * arms.len()})
        );
        return Ok(true);
    }
    let mut harness = Program(options.harness.ok_or(USAGE)?);
    let receipts = replay(
        &rows,
        &arms,
        &options.repo,
        &options.state,
        &mut harness,
        &mut check,
    )?;
    let table = report(&rows, &arms, &receipts, &[], deck.max_identical_discordance);
    println!("{table}");
    Ok(table["accepted"] == true)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if matches!(arguments.first().map(String::as_str), Some("--help" | "-h")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match parse(&arguments).and_then(run) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(reason) => {
            eprintln!("plangraph-replay: {reason}");
            ExitCode::from(2)
        }
    }
}
