use plangraph_cli::build_cache_experiment::{counts, recommend, run, Config, Sample, Variant};
use std::{fs, path::PathBuf};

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
