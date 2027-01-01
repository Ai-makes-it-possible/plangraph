//! Report-only comparison of Rust build configurations on one host.
//!
//! Each variant is a set of environment overrides for `cargo test --no-run --locked`. Every round builds each
//! variant cold in a fresh target, then warm in the same target, and records wall seconds, process-tree CPU
//! seconds, allocated target bytes, compiler-cache counters, lock wait, exit and the test counts of the chosen
//! suite. The command never changes a host or CI setting; it only prints a report and a per-variant verdict.
use serde::Serialize;
use std::{
    collections::HashSet,
    fs, io,
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Adoption threshold of the item: at least this percent less median cold CPU seconds or target bytes.
pub const THRESHOLD_PERCENT: f64 = 30.0;
/// A build or a suite that runs longer than this is a failed sample.
const SAMPLE_LIMIT: Duration = Duration::from_secs(2 * 3600);
/// Settings that would move the disposable target or its intermediate files elsewhere.
const TARGET_KEYS: [&str; 3] = [
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_BUILD_BUILD_DIR",
];
/// Lock wait seconds below which a variant is not counted as queueing on the host.
pub const LOCK_TOLERANCE_S: f64 = 0.1;

const USAGE: &str = "usage: plangraph build-cache-experiment --source DIR --work DIR [--rounds N] [--baseline NAME] \
[--cargo PATH] [--build-args 'CARGO BUILD ARGS'] [--suite 'CARGO TEST ARGS'] --variant NAME[,KEY=VALUE...] [--variant ...]";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    pub variant: String,
    pub round: u32,
    pub phase: String,
    pub wall_s: f64,
    pub cpu_s: f64,
    pub target_bytes: u64,
    pub cache_hits: Option<u64>,
    pub cache_misses: Option<u64>,
    pub lock_wait_s: f64,
    pub exit: i32,
    pub passed: u64,
    pub failed: u64,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub source: PathBuf,
    pub work: PathBuf,
    pub cargo: PathBuf,
    pub rounds: u32,
    pub variants: Vec<Variant>,
    pub build: Vec<String>,
    pub suite: Vec<String>,
    pub home: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    pub variant: String,
    pub cpu_reduction_percent: Option<f64>,
    pub disk_reduction_percent: Option<f64>,
    pub adopt: bool,
    pub reasons: Vec<String>,
}

/// The run's own folder below the work directory: every target lives in it, and it goes with the run.
struct Owned(PathBuf);

impl Owned {
    fn new(work: &Path) -> io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = work.join(format!("run-{}-{nanos}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run every variant for every round, alternating the order, and return one cold and one warm sample each.
/// Variant names are labels only: the targets are numbered inside the run's own folder, and each sample is
/// printed to stderr when it is finished.
pub fn run(config: &Config) -> io::Result<Vec<Sample>> {
    fs::create_dir_all(&config.work)?;
    let (work, source) = (
        fs::canonicalize(&config.work)?,
        fs::canonicalize(&config.source)?,
    );
    let owned = Owned::new(&work)?;
    let mut samples = Vec::new();
    for round in 0..config.rounds {
        let shift = round as usize % config.variants.len().max(1);
        let mut order: Vec<usize> = (0..config.variants.len()).collect();
        order.rotate_left(shift);
        for index in order {
            let variant = &config.variants[index];
            let target = owned.0.join(format!("v{index}-r{round}"));
            for phase in ["cold", "warm"] {
                let sample = measure(config, (&work, &source), variant, round, &target, phase)?;
                eprintln!("{}", serde_json::to_string(&sample).unwrap_or_default());
                samples.push(sample);
            }
            // A build that failed before it made its target leaves nothing to remove.
            match fs::remove_dir_all(&target) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
    Ok(samples)
}

/// Run one cargo command; a stall past the limit or a start that fails is a failed sample.
fn finished(command: &mut Command) -> (i32, String) {
    match pg_worker_core::host_command::capture(command.stdin(Stdio::null()), SAMPLE_LIMIT) {
        Ok(out) => (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ),
        Err(_) => (-3, String::new()),
    }
}

fn measure(
    config: &Config,
    (work, source): (&Path, &Path),
    variant: &Variant,
    round: u32,
    target: &Path,
    phase: &str,
) -> io::Result<Sample> {
    let (_guard, lock_wait_s) = lock(&work.join("experiment.lock"))?;
    let before = cache(config);
    let cpu = children_cpu();
    let started = Instant::now();
    // The build and the suite select the same packages, so the suite compiles nothing more.
    let mut build = cargo(
        config,
        source,
        variant,
        target,
        &["test", "--no-run", "--locked"],
    );
    let (mut exit, _) = finished(build.args(&config.suite).args(&config.build));
    let wall_s = started.elapsed().as_secs_f64();
    let cpu_s = children_cpu() - cpu;
    let after = cache(config);
    // The size is read right after the timed build, before the suite runs.
    let size = allocated(target);
    let (mut passed, mut failed) = (0, 0);
    if phase == "warm" && exit == 0 {
        let mut suite = cargo(config, source, variant, target, &["test", "--locked"]);
        let (code, stdout) = finished(suite.args(&config.suite).args(&config.build));
        (passed, failed) = counts(&stdout);
        exit = code;
    }
    if size.is_none() && exit == 0 {
        // A size that could not be read completely is no size.
        exit = -2;
    }
    Ok(Sample {
        variant: variant.name.clone(),
        round,
        phase: phase.into(),
        wall_s,
        cpu_s,
        target_bytes: size.unwrap_or(0),
        cache_hits: after.zip(before).map(|(a, b)| a.0.saturating_sub(b.0)),
        cache_misses: after.zip(before).map(|(a, b)| a.1.saturating_sub(b.1)),
        lock_wait_s,
        exit,
        passed,
        failed,
    })
}

fn cargo(
    config: &Config,
    source: &Path,
    variant: &Variant,
    target: &Path,
    args: &[&str],
) -> Command {
    let mut command = Command::new(&config.cargo);
    command
        .args(args)
        .current_dir(source)
        .envs(variant.env.iter().map(|(k, v)| (k, v)));
    for key in TARGET_KEYS {
        command.env(key, target);
    }
    command
}

/// Hits and misses of the host compiler cache, when its service answers.
fn cache(config: &Config) -> Option<(u64, u64)> {
    let home = config.home.as_deref()?;
    let stats = pg_worker_core::compiler_cache::stats(home).ok()?;
    Some((stats.hits, stats.misses))
}

/// Sum the `passed` and `failed` counts of every `test result:` line.
pub fn counts(output: &str) -> (u64, u64) {
    let number = |line: &str, word: &str| {
        line.split(';')
            .find_map(|part| part.trim().strip_suffix(word))
            .and_then(|head| head.split_whitespace().last())
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
    };
    output
        .lines()
        .filter(|line| line.starts_with("test result:"))
        .fold((0, 0), |(p, f), line| {
            (p + number(line, " passed"), f + number(line, " failed"))
        })
}

fn children_cpu() -> f64 {
    let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };
    // SAFETY: `usage` is a valid, writable rusage.
    unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) };
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

/// Allocated bytes below `dir`, counting blocks rather than apparent sizes and every hard-linked file
/// once. `None` when an entry cannot be read.
fn allocated(dir: &Path) -> Option<u64> {
    let mut total = 0;
    let mut seen = HashSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).ok()?;
        if meta.is_dir() {
            total += meta.blocks() * 512;
            for entry in fs::read_dir(&path).ok()? {
                pending.push(entry.ok()?.path());
            }
        } else if seen.insert((meta.dev(), meta.ino())) {
            total += meta.blocks() * 512;
        }
    }
    Some(total)
}

/// Take the experiment lock, so a second experiment on the host queues and the wait is recorded.
fn lock(path: &Path) -> io::Result<(fs::File, f64)> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let started = Instant::now();
    // SAFETY: the descriptor is owned by `file`, which outlives the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((file, started.elapsed().as_secs_f64()))
}

fn median(values: &mut [f64]) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    (n != 0).then(|| {
        if n % 2 == 1 {
            values[n / 2]
        } else {
            (values[n / 2 - 1] + values[n / 2]) / 2.0
        }
    })
}

/// Judge every variant against `baseline`. Only complete, paired, test-identical rows without new lock waits
/// can recommend adoption, and only when median cold CPU or target bytes drop by the threshold.
pub fn recommend(samples: &[Sample], baseline: &str, rounds: u32) -> Vec<Verdict> {
    let rows = |name: &str, phase: &str| -> Vec<&Sample> {
        samples
            .iter()
            .filter(|s| s.variant == name && s.phase == phase)
            .collect()
    };
    let names: Vec<&str> = samples.iter().fold(Vec::new(), |mut acc, s| {
        if !acc.contains(&s.variant.as_str()) {
            acc.push(&s.variant);
        }
        acc
    });
    let complete = |name: &str| {
        ["cold", "warm"].iter().all(|phase| {
            let rows = rows(name, phase);
            let mut ids: Vec<u32> = rows.iter().map(|s| s.round).collect();
            ids.sort_unstable();
            ids.iter().copied().eq(0..rounds) && rows.iter().all(|s| s.exit == 0)
        })
    };
    let results = |name: &str| -> Vec<(u64, u64)> {
        rows(name, "warm")
            .iter()
            .map(|s| (s.passed, s.failed))
            .collect()
    };
    let locks = |name: &str| -> f64 {
        samples
            .iter()
            .filter(|s| s.variant == name)
            .map(|s| s.lock_wait_s)
            .fold(0.0, f64::max)
    };
    let reduction = |name: &str, field: fn(&Sample) -> f64| -> Option<f64> {
        let mut base: Vec<f64> = rows(baseline, "cold").into_iter().map(field).collect();
        let mut this: Vec<f64> = rows(name, "cold").into_iter().map(field).collect();
        let (b, v) = (median(&mut base)?, median(&mut this)?);
        (b > 0.0).then(|| (b - v) * 100.0 / b)
    };
    let wins = |name: &str, field: fn(&Sample) -> f64| -> bool {
        let mut base: Vec<f64> = rows(baseline, "cold").into_iter().map(field).collect();
        let mut this: Vec<f64> = rows(name, "cold").into_iter().map(field).collect();
        match (median(&mut base), median(&mut this)) {
            (Some(b), Some(v)) => b > 0.0 && (b - v) * 100.0 >= THRESHOLD_PERCENT * b,
            _ => false,
        }
    };
    let mut verdicts = Vec::new();
    for name in names.into_iter().filter(|name| *name != baseline) {
        let mut reasons = Vec::new();
        if rows(baseline, "cold").is_empty() {
            reasons.push("baseline absent".to_string());
        }
        if !complete(name) || !complete(baseline) {
            reasons.push("incomplete or failed paired rounds".into());
        }
        let (theirs, ours) = (results(baseline), results(name));
        let uniform = |set: &[(u64, u64)]| set.windows(2).all(|w| w[0] == w[1]);
        if theirs.is_empty()
            || ours.is_empty()
            || !uniform(&theirs)
            || !uniform(&ours)
            || theirs[0] != ours[0]
            || theirs[0].0 == 0
        {
            reasons.push("test results are not identical and non-empty".into());
        }
        if locks(name) > locks(baseline) + LOCK_TOLERANCE_S {
            reasons.push("new lock waits".into());
        }
        let cpu = wins(name, |s| s.cpu_s);
        let disk = wins(name, |s| s.target_bytes as f64);
        if !cpu && !disk {
            reasons.push("no reduction reaches the threshold".into());
        }
        verdicts.push(Verdict {
            variant: name.to_string(),
            cpu_reduction_percent: reduction(name, |s| s.cpu_s),
            disk_reduction_percent: reduction(name, |s| s.target_bytes as f64),
            adopt: reasons.is_empty(),
            reasons,
        });
    }
    verdicts
}

/// Arguments with their boundaries, as a shell would split them.
fn words(value: &str) -> Result<Vec<String>, String> {
    shlex::split(value).ok_or_else(|| "unbalanced quotes in the arguments".to_owned())
}

fn config(args: &[String]) -> Result<(Config, String), String> {
    let mut config = Config {
        source: PathBuf::new(),
        work: PathBuf::new(),
        cargo: "cargo".into(),
        rounds: 3,
        variants: Vec::new(),
        build: Vec::new(),
        suite: vec!["-p".into(), "plangraph-cli".into(), "--lib".into()],
        home: std::env::var_os("HOME").map(PathBuf::from),
    };
    let mut baseline = String::new();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--source" => config.source = std::path::absolute(value).map_err(|e| e.to_string())?,
            "--work" => config.work = std::path::absolute(value).map_err(|e| e.to_string())?,
            "--cargo" => config.cargo = value.into(),
            "--baseline" => baseline = value.clone(),
            "--rounds" => config.rounds = value.parse().map_err(|_| "bad --rounds")?,
            "--build-args" => config.build = words(value)?,
            "--suite" => config.suite = words(value)?,
            "--variant" => {
                let mut parts = value.split(',');
                let name = parts
                    .next()
                    .filter(|n| !n.is_empty())
                    .ok_or("empty variant")?;
                let env: Vec<(String, String)> = parts
                    .map(|pair| {
                        pair.split_once('=')
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .ok_or_else(|| format!("variant setting {pair} needs KEY=VALUE"))
                    })
                    .collect::<Result<_, _>>()?;
                if let Some((key, _)) = env
                    .iter()
                    .find(|(key, _)| TARGET_KEYS.contains(&key.as_str()))
                {
                    return Err(format!("variant setting {key} would move the owned target"));
                }
                if config.variants.iter().any(|v| v.name == name) {
                    return Err(format!("variant {name} is given twice"));
                }
                config.variants.push(Variant {
                    name: name.into(),
                    env,
                });
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    if config.source.as_os_str().is_empty() || config.work.as_os_str().is_empty() {
        return Err("--source and --work are required".into());
    }
    let moves = |arg: &String| {
        ["--target-dir", "--build-dir"]
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    };
    if config.build.iter().chain(&config.suite).any(moves) {
        return Err("--target-dir and --build-dir would move the owned target".into());
    }
    if config.variants.len() < 2 || config.rounds == 0 {
        return Err("give at least two --variant and --rounds of 1 or more".into());
    }
    if baseline.is_empty() {
        baseline = config.variants[0].name.clone();
    }
    if !config.variants.iter().any(|v| v.name == baseline) {
        return Err(format!("baseline {baseline} is not a variant"));
    }
    Ok((config, baseline))
}

/// The arguments as they are reported: the password of a URL and the value of a setting named
/// like a credential never reach the report.
pub fn redact(args: &[String]) -> Vec<String> {
    const NAMES: [&str; 5] = ["token", "password", "secret", "credential", "auth"];
    args.iter()
        .map(|arg| {
            let mut shown = arg.clone();
            if let Some((scheme, rest)) = arg.split_once("://") {
                let host = rest.split('/').next().unwrap_or(rest);
                if let Some((_, after)) = host.rsplit_once('@') {
                    shown = format!("{scheme}://<redacted>@{after}{}", &rest[host.len()..]);
                }
            }
            // Every `name=value` part is read, so `--config=registry.token=VALUE` is covered too.
            let mut kept = String::new();
            let mut key = String::new();
            let mut rest = shown.as_str();
            while let Some((before, after)) = rest.split_once('=') {
                key.push_str(&before.to_lowercase());
                kept.push_str(before);
                kept.push('=');
                if NAMES.iter().any(|name| key.contains(name)) {
                    kept.push_str("<redacted>");
                    return kept;
                }
                key.clear();
                rest = after;
            }
            kept.push_str(rest);
            kept
        })
        .collect()
}

/// What the trials ran on: the source revision, the toolchain and the effective arguments.
fn inputs(config: &Config) -> serde_json::Value {
    let said = |mut command: Command| {
        command
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let mut git = Command::new("git");
    git.args(["rev-parse", "HEAD"]).current_dir(&config.source);
    let mut cargo = Command::new(&config.cargo);
    cargo.arg("--version");
    serde_json::json!({
        "source_revision": said(git),
        "cargo_version": said(cargo),
        "build_args": redact(&config.build),
        "suite_args": redact(&config.suite),
        "rounds": config.rounds,
    })
}

/// Entry of `plangraph build-cache-experiment`: print the samples and the verdicts as JSON.
pub fn cli(args: &[String]) -> i32 {
    if args == ["--help"] || args == ["-h"] {
        println!("{USAGE}");
        return 0;
    }
    let result = config(args).and_then(|(config, baseline)| {
        let samples = run(&config).map_err(|error| error.to_string())?;
        let verdicts = recommend(&samples, &baseline, config.rounds);
        serde_json::to_string_pretty(&serde_json::json!({
            "inputs": inputs(&config),
            "baseline": baseline,
            "threshold_percent": THRESHOLD_PERCENT,
            "samples": samples,
            "verdicts": verdicts,
        }))
        .map_err(|error| error.to_string())
    });
    match result {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(message) => {
            eprintln!("build-cache-experiment: {message}\n{USAGE}");
            2
        }
    }
}
