#![cfg(target_os = "linux")]
use plangraph_cli::build_cache_experiment::{
    cli, counts, recommend, run, shown, Config, Sample, Variant,
};
use std::{fs, path::PathBuf};

const PLANT: &str = "PLANTED-5f3c9a";

/// The real program, with the planted value in every argument, setting and comma position.
fn planted(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("build-cache-experiment")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let mut seen = String::from_utf8_lossy(&output.stdout).into_owned();
    seen.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), seen)
}

/// No output, error or written report repeats a value that is not on the list of safe arguments.
#[test]
fn the_report_and_the_errors_never_repeat_a_planted_value() {
    let dir = tempfile::tempdir().unwrap();
    let (source, cargo) = fake(dir.path(), WRITES);
    let at = |name: &str| dir.path().join(name).display().to_string();
    let (source, work, cargo) = (
        source.display().to_string(),
        at("work"),
        cargo.display().to_string(),
    );
    let planted_args = format!(
        "-p {PLANT} --profile {PLANT} --target={PLANT} -j {PLANT} --features {PLANT} \
         --config registry.token={PLANT} --config={PLANT} --{PLANT} {PLANT}"
    );
    let variant = format!("{PLANT},{PLANT}=1,X_{PLANT}={PLANT}");
    let named = format!("a,{PLANT}");
    let open = format!("'{PLANT}");
    let moved = format!("--target-dir {PLANT}");
    let flag = format!("--{PLANT}");
    let runs: Vec<Vec<&str>> = vec![
        // A run to the end: every argument and setting carries the value.
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--cargo",
            &cargo,
            "--rounds",
            "1",
            "--build-args",
            &planted_args,
            "--suite",
            &planted_args,
            "--variant",
            "off",
            "--variant",
            &variant,
            "--baseline",
            "off",
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            &variant,
            "--variant",
            &variant,
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "off,A",
            "--variant",
            &variant,
        ],
        vec!["--source", &source, "--work", &work, "--variant", &named],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "a,CARGO_TARGET_DIR=x",
            "--variant",
            &variant,
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "a",
            "--variant",
            "b",
            "--baseline",
            PLANT,
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "a",
            "--variant",
            "b",
            "--rounds",
            PLANT,
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "a",
            "--variant",
            "b",
            "--build-args",
            &open,
        ],
        vec![
            "--source",
            &source,
            "--work",
            &work,
            "--variant",
            "a",
            "--variant",
            "b",
            "--build-args",
            &moved,
        ],
        vec!["--source", &source, "--work", &work, &flag, PLANT],
        vec!["--source", &source, "--work", &work, PLANT],
    ];
    for args in runs {
        let (_, seen) = planted(dir.path(), &args);
        assert!(!seen.contains(PLANT), "{args:?} printed the value:\n{seen}");
    }
    // Nothing the run wrote repeats it either.
    for entry in fs::read_dir(dir.path().join("work"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let text = fs::read_to_string(entry.path()).unwrap_or_default();
        assert!(!text.contains(PLANT), "{:?}", entry.path());
    }
}

/// Known safe arguments are printed; everything else only by its position.
#[test]
fn a_known_argument_is_printed_and_any_other_only_by_position() {
    let known = vec!["plangraph-cli".to_owned()];
    let args: Vec<String> = [
        "-p",
        "plangraph-cli",
        "--release",
        "--profile=release",
        "-j",
        "8",
        "-p",
        "x",
        "--config",
        "a=b",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        shown(&args, &known).join(" "),
        "-p plangraph-cli --release --profile=release -j 8 -p <not shown> <argument 9 not shown> <argument 10 not shown>"
    );
}

fn sample(variant: &str, round: u32, phase: &str, cpu: f64, bytes: u64) -> Sample {
    Sample {
        variant: variant.into(),
        round,
        phase: phase.into(),
        wall_s: 1.0,
        cpu_s: cpu,
        target_bytes: bytes,
        cache_hits: None,
        cache_misses: None,
        lock_wait_s: 0.0,
        exit: 0,
        passed: if phase == "warm" { 5 } else { 0 },
        failed: 0,
    }
}

/// Three matched rounds of a baseline (100 cpu seconds, 1000 bytes) and one candidate.
fn matrix(cpu: f64, bytes: u64) -> Vec<Sample> {
    let mut rows = Vec::new();
    for round in 0..3 {
        for phase in ["cold", "warm"] {
            rows.push(sample("base", round, phase, 100.0, 1000));
            rows.push(sample("cand", round, phase, cpu, bytes));
        }
    }
    rows
}

fn adopt(rows: &[Sample]) -> (bool, Vec<String>) {
    let verdict = recommend(rows, "base", 3).remove(0);
    (verdict.adopt, verdict.reasons)
}

#[test]
fn build_cache_experiment_recommends_only_measured_parity() {
    // Exactly the threshold adopts; just below it does not.
    assert!(adopt(&matrix(70.0, 1000)).0);
    assert!(!adopt(&matrix(70.5, 1000)).0);
    // CPU and disk wins count independently.
    assert!(adopt(&matrix(100.0, 700)).0);
    assert!(adopt(&matrix(10.0, 1000)).0);
    assert!(!adopt(&matrix(90.0, 900)).0);
    // Different test results refuse adoption.
    let mut rows = matrix(10.0, 100);
    rows.iter_mut()
        .filter(|s| s.variant == "cand" && s.phase == "warm")
        .for_each(|s| s.failed = 1);
    assert!(adopt(&rows).1.iter().any(|r| r.contains("test results")));
    // A missing round, a failed build and a new lock wait each refuse.
    let mut rows = matrix(10.0, 100);
    rows.retain(|s| !(s.variant == "cand" && s.round == 2));
    assert!(adopt(&rows).1.iter().any(|r| r.contains("incomplete")));
    let mut rows = matrix(10.0, 100);
    rows.iter_mut().find(|s| s.variant == "cand").unwrap().exit = 101;
    assert!(!adopt(&rows).0);
    let mut rows = matrix(10.0, 100);
    rows.iter_mut()
        .find(|s| s.variant == "cand")
        .unwrap()
        .lock_wait_s = 5.0;
    assert!(adopt(&rows).1.iter().any(|r| r.contains("lock")));
    // Without a baseline there is nothing to compare.
    assert!(recommend(&matrix(10.0, 100), "absent", 3)
        .iter()
        .all(|v| !v.adopt));
}

#[test]
fn build_cache_experiment_counts_test_results() {
    let output = "test result: ok. 3 passed; 1 failed; 0 ignored\nnoise\ntest result: ok. 4 passed; 0 failed\n";
    assert_eq!(counts(output), (7, 1));
}

#[test]
fn build_cache_experiment_emits_paired_results_and_preserves_targets() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    let cargo = dir.path().join("fake-cargo");
    pg_worker_core::executable_test_support::write_executable(
        &cargo,
        "#!/bin/sh\nmkdir -p \"$CARGO_TARGET_DIR\"\nhead -c \"${EXP_BYTES:-4096}\" /dev/zero > \"$CARGO_TARGET_DIR/artifact\"\n\
         case \"$*\" in *--no-run*) ;; *) echo 'test result: ok. 3 passed; 0 failed; 0 ignored';; esac\n",
    );
    let config = Config {
        source: source.clone(),
        work: dir.path().join("work"),
        cargo,
        rounds: 2,
        variants: vec![
            Variant {
                name: "base".into(),
                env: vec![("EXP_BYTES".into(), "400000".into())],
            },
            Variant {
                name: "lean".into(),
                env: vec![("EXP_BYTES".into(), "8".into())],
            },
        ],
        build: vec!["-p".into(), "x".into()],
        suite: vec!["-p".into(), "x".into()],
        home: None,
    };
    let samples = run(&config).unwrap();
    assert_eq!(samples.len(), 8);
    // The variant order alternates between rounds.
    assert_eq!(samples[0].variant, "base");
    assert_eq!(samples[4].variant, "lean");
    assert!(samples
        .iter()
        .all(|s| s.exit == 0 && s.cache_hits.is_none()));
    assert!(samples
        .iter()
        .filter(|s| s.phase == "warm")
        .all(|s| (s.passed, s.failed) == (3, 0)));
    let bytes = |name: &str| {
        samples
            .iter()
            .find(|s| s.variant == name)
            .unwrap()
            .target_bytes
    };
    assert!(bytes("base") > bytes("lean") + 300_000);
    let verdict = recommend(&samples, "base", 2).remove(0);
    assert!(verdict.adopt, "{:?}", verdict.reasons);
    // Targets are disposable and the source is untouched; only the lock file stays.
    let left: Vec<PathBuf> = fs::read_dir(&config.work)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(left, vec![config.work.join("experiment.lock")]);
    assert_eq!(fs::read_dir(&source).unwrap().count(), 0);
}

fn fake(dir: &std::path::Path, body: &str) -> (PathBuf, PathBuf) {
    let source = dir.join("source");
    fs::create_dir_all(&source).unwrap();
    let cargo = dir.join("fake-cargo");
    pg_worker_core::executable_test_support::write_executable(&cargo, body);
    (source, cargo)
}

fn config_of(source: PathBuf, work: PathBuf, cargo: PathBuf, names: &[&str]) -> Config {
    Config {
        source,
        work,
        cargo,
        rounds: 1,
        variants: names
            .iter()
            .map(|name| Variant {
                name: (*name).into(),
                env: vec![],
            })
            .collect(),
        build: vec![],
        suite: vec![],
        home: None,
    }
}

const WRITES: &str = "#!/bin/sh\nmkdir -p \"$CARGO_TARGET_DIR\"\nhead -c 400000 /dev/zero > \"$CARGO_TARGET_DIR/artifact\"\nln \"$CARGO_TARGET_DIR/artifact\" \"$CARGO_TARGET_DIR/linked\"\ncase \"$*\" in *--no-run*) ;; *) echo 'test result: ok. 1 passed; 0 failed';; esac\n";

/// A variant name is a label: a name with a path in it neither reaches nor deletes anything outside the run.
#[test]
fn build_cache_experiment_never_deletes_outside_its_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (source, cargo) = fake(dir.path(), WRITES);
    let keep = dir.path().join("x-0");
    fs::create_dir(&keep).unwrap();
    fs::write(keep.join("precious"), "1").unwrap();
    let config = config_of(source, dir.path().join("work"), cargo, &["../x", "y"]);
    run(&config).unwrap();
    assert!(keep.join("precious").exists());
    let left: Vec<_> = fs::read_dir(&config.work).unwrap().collect();
    assert_eq!(left.len(), 1, "only the lock file stays");
}

/// A hard link is one allocation, and a relative work directory measures the target cargo really used.
#[test]
fn build_cache_experiment_counts_links_once_and_resolves_relative_work() {
    let dir = tempfile::tempdir().unwrap();
    let (source, cargo) = fake(dir.path(), WRITES);
    let relative = PathBuf::from(format!("bce-relative-{}", std::process::id()));
    let config = config_of(source, relative.clone(), cargo, &["a", "b"]);
    let samples = run(&config).unwrap();
    let _ = fs::remove_dir_all(&relative);
    for sample in &samples {
        assert!(sample.exit == 0, "{sample:?}");
        assert!(sample.target_bytes >= 400_000, "{sample:?}");
        assert!(sample.target_bytes < 700_000, "{sample:?}");
    }
}

/// Duplicate names and settings that would move the owned target are refused before anything runs.
#[test]
fn build_cache_experiment_refuses_duplicates_and_target_overrides() {
    let args = |extra: &[&str]| -> Vec<String> {
        ["--source", "/tmp", "--work", "/tmp/w"]
            .iter()
            .chain(extra)
            .map(|s| (*s).to_owned())
            .collect()
    };
    let two = ["--variant", "a", "--variant", "b"];
    assert_eq!(cli(&args(&["--variant", "a", "--variant", "a"])), 2);
    assert_eq!(
        cli(&args(&[
            "--variant",
            "a",
            "--variant",
            "b,CARGO_TARGET_DIR=/x"
        ])),
        2
    );
    assert_eq!(
        cli(&args(&[
            "--variant",
            "a",
            "--variant",
            "b,CARGO_BUILD_BUILD_DIR=/x"
        ])),
        2
    );
    let mut moved = args(&["--build-args", "--target-dir /x"]);
    moved.extend(two.iter().map(|s| (*s).to_owned()));
    assert_eq!(cli(&moved), 2);
    let mut open = args(&["--suite", "'unbalanced"]);
    open.extend(two.iter().map(|s| (*s).to_owned()));
    assert_eq!(cli(&open), 2);
}

/// Two rows of one round do not make two rounds.
#[test]
fn build_cache_experiment_needs_each_round_once() {
    let mut rows = matrix(10.0, 100);
    for row in rows.iter_mut().filter(|s| s.round == 2) {
        row.round = 1;
    }
    assert!(recommend(&rows, "base", 3).iter().all(|v| !v.adopt));
}
