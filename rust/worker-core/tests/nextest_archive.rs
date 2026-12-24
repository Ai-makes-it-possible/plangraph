//! The nextest archive store: one producer per key, and nothing published by a failed build.
use pg_worker_core::nextest_archive::{ensure, Inputs, Published};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    },
    thread,
    time::Duration,
};

const HEAD: Inputs<'static> = Inputs {
    workspace: "rust/Cargo.toml",
    rust_tree: "tree-one",
    toolchain: "rustc 1.0.0",
    target: "x86_64-unknown-linux-gnu",
    profile: "test",
    features: &["alpha", "beta"],
    rust_flags: "",
};

fn produce(store: &Path, inputs: &Inputs, builds: &AtomicUsize) -> io::Result<Published> {
    ensure(store, inputs, |staged| {
        builds.fetch_add(1, Ordering::SeqCst);
        let mut file = fs::File::create(staged)?;
        // Stay in the build long enough for the other callers to arrive.
        thread::sleep(Duration::from_millis(100));
        file.write_all(b"archive")
    })
}

#[test]
fn concurrent_callers_of_one_head_build_once() {
    let store = tempfile::tempdir().unwrap();
    let (builds, start) = (AtomicUsize::new(0), Barrier::new(3));
    let results: Vec<_> = thread::scope(|scope| {
        let callers: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    produce(store.path(), &HEAD, &builds).unwrap()
                })
            })
            .collect();
        callers.into_iter().map(|c| c.join().unwrap()).collect()
    });
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    assert_eq!(results.iter().filter(|r| !r.reused).count(), 1);
    for result in &results {
        assert_eq!(result.archive, results[0].archive);
        assert_eq!(result.bytes, 7);
    }
    assert_eq!(fs::read(&results[0].archive).unwrap(), b"archive");
}

#[test]
fn a_changed_input_builds_another_archive_and_feature_order_does_not() {
    let store = tempfile::tempdir().unwrap();
    let builds = AtomicUsize::new(0);
    let first = produce(store.path(), &HEAD, &builds).unwrap();
    let reordered = Inputs {
        features: &["beta", "alpha", "beta"],
        ..HEAD
    };
    assert!(produce(store.path(), &reordered, &builds).unwrap().reused);
    for changed in [
        Inputs {
            workspace: "other/Cargo.toml",
            ..HEAD
        },
        Inputs {
            rust_tree: "tree-two",
            ..HEAD
        },
        Inputs {
            toolchain: "rustc 1.0.1",
            ..HEAD
        },
        Inputs {
            target: "aarch64-unknown-linux-gnu",
            ..HEAD
        },
        Inputs {
            profile: "ci",
            ..HEAD
        },
        Inputs {
            features: &["alpha"],
            ..HEAD
        },
        Inputs {
            rust_flags: "-C debuginfo=0",
            ..HEAD
        },
    ] {
        let other = produce(store.path(), &changed, &builds).unwrap();
        assert!(!other.reused, "{changed:?}");
        assert_ne!(other.archive, first.archive, "{changed:?}");
    }
    assert_eq!(builds.load(Ordering::SeqCst), 8);
}

#[test]
fn a_failed_or_empty_build_publishes_nothing() {
    let store = tempfile::tempdir().unwrap();
    let failed = ensure(store.path(), &HEAD, |staged| {
        fs::write(staged, b"partial")?;
        Err(io::Error::other("compile error"))
    });
    assert_eq!(failed.unwrap_err().to_string(), "compile error");
    let empty = ensure(store.path(), &HEAD, |staged| fs::write(staged, b""));
    assert!(empty.unwrap_err().to_string().contains("empty"));
    // Only the lock anchor stays behind.
    let left: Vec<_> = fs::read_dir(store.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, [format!("{}.lock", HEAD.key())]);
    let builds = AtomicUsize::new(0);
    assert!(!produce(store.path(), &HEAD, &builds).unwrap().reused);
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[test]
fn the_next_producer_clears_what_a_killed_one_left() {
    let store = tempfile::tempdir().unwrap();
    let [own, other] = [HEAD.key(), "another-key".to_owned()]
        .map(|key| store.path().join(format!("{key}.building-dead")));
    for directory in [&own, &other] {
        fs::create_dir(directory).unwrap();
        fs::write(directory.join("archive.tar.zst"), b"partial").unwrap();
    }
    let builds = AtomicUsize::new(0);
    assert!(!produce(store.path(), &HEAD, &builds).unwrap().reused);
    assert!(!own.exists(), "the key's own leftover stays");
    assert!(
        other.exists(),
        "another key's producer may still be writing"
    );
}
