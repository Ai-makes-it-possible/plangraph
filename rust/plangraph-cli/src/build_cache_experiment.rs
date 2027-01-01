//! Report-only comparison of Rust build configurations on one host.
//!
//! Each variant is a set of environment overrides for `cargo test --no-run --locked`. Every round builds each
//! variant cold in a fresh target, then warm in the same target, and records wall seconds, process-tree CPU
//! seconds, allocated target bytes, compiler-cache counters, lock wait, exit and the test counts of the chosen
//! suite. The command never changes a host or CI setting; it only prints a report and a per-variant verdict.
use serde::Serialize;
use std::{
    fs, io,
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

/// Adoption threshold of the item: at least this percent less median cold CPU seconds or target bytes.
pub const THRESHOLD_PERCENT: f64 = 30.0;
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

/// Run every variant for every round, alternating the order, and return one cold and one warm sample each.
pub fn run(config: &Config) -> io::Result<Vec<Sample>> {
    fs::create_dir_all(&config.work)?;
    let mut samples = Vec::new();
    for round in 0..config.rounds {
        let shift = round as usize % config.variants.len().max(1);
        let mut order: Vec<&Variant> = config.variants.iter().collect();
        order.rotate_left(shift);
        for variant in order {
            let target = config.work.join(format!("{}-{round}", variant.name));
            let _ = fs::remove_dir_all(&target);
            samples.push(measure(config, variant, round, &target, "cold")?);
            samples.push(measure(config, variant, round, &target, "warm")?);
            fs::remove_dir_all(&target)?;
        }
    }
    Ok(samples)
}

fn measure(
    config: &Config,
    variant: &Variant,
    round: u32,
    target: &Path,
    phase: &str,
) -> io::Result<Sample> {
    let (_guard, lock_wait_s) = lock(&config.work.join("experiment.lock"))?;
    let before = cache(config);
    let cpu = children_cpu();
    let started = Instant::now();
    let built = cargo(config, variant, target, &["test", "--no-run", "--locked"])
        .args(&config.build)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    let wall_s = started.elapsed().as_secs_f64();
    let cpu_s = children_cpu() - cpu;
    let after = cache(config);
    let (mut passed, mut failed) = (0, 0);
    let mut exit = built.code().unwrap_or(-1);
    if phase == "warm" && built.success() {
        let mut args = vec!["test".to_string(), "--locked".to_string()];
        args.extend(config.suite.iter().cloned());
        let output = cargo(config, variant, target, &[])
            .args(&args[..])
            .stderr(Stdio::null())
            .output()?;
        (passed, failed) = counts(&String::from_utf8_lossy(&output.stdout));
        if !output.status.success() {
            exit = output.status.code().unwrap_or(-1);
        }
    }
    Ok(Sample {
        variant: variant.name.clone(),
        round,
        phase: phase.into(),
        wall_s,
        cpu_s,
        target_bytes: allocated(target),
        cache_hits: after.zip(before).map(|(a, b)| a.0.saturating_sub(b.0)),
        cache_misses: after.zip(before).map(|(a, b)| a.1.saturating_sub(b.1)),
        lock_wait_s,
        exit,
        passed,
        failed,
    })
}

fn cargo(config: &Config, variant: &Variant, target: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(&config.cargo);
    command
        .args(args)
        .current_dir(&config.source)
        .env("CARGO_TARGET_DIR", target)
        .envs(variant.env.iter().map(|(k, v)| (k, v)));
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

/// Allocated bytes below `dir`, counting blocks rather than apparent sizes.
fn allocated(dir: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        total += meta.blocks() * 512;
        if meta.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path()),
            );
        }
    }
    total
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
            rows.len() == rounds as usize && rows.iter().all(|s| s.exit == 0)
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
            "--source" => config.source = value.into(),
            "--work" => config.work = value.into(),
            "--cargo" => config.cargo = value.into(),
            "--baseline" => baseline = value.clone(),
            "--rounds" => config.rounds = value.parse().map_err(|_| "bad --rounds")?,
            "--build-args" => config.build = value.split_whitespace().map(String::from).collect(),
            "--suite" => config.suite = value.split_whitespace().map(String::from).collect(),
            "--variant" => {
                let mut parts = value.split(',');
                let name = parts
                    .next()
                    .filter(|n| !n.is_empty())
                    .ok_or("empty variant")?;
                let env = parts
                    .map(|pair| {
                        pair.split_once('=')
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .ok_or_else(|| format!("variant setting {pair} needs KEY=VALUE"))
                    })
                    .collect::<Result<_, _>>()?;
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
