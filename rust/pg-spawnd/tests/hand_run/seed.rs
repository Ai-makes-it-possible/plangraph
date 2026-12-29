use super::*;
use std::time::Instant;

/// Write one fixture file, creating its parent directories.
fn write(path: PathBuf, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Build the fixture offline using the test toolchain and report just Cargo's time.
fn build(checkout: &Path, home: &Path, target: &Path, label: &str) -> String {
    let start = Instant::now();
    let output = Command::new(env!("CARGO"))
        .current_dir(checkout)
        .env("CARGO_HOME", home)
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_BUILD_BUILD_DIR", target)
        .args(["build", "--offline", "--color=never", "-v"])
        .output()
        .unwrap();
    println!(
        "fixture {label} first build: {:.3}s",
        start.elapsed().as_secs_f64()
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    stderr
}

/// Materialize one offline registry package without using the host's registry cache.
fn registry(index: &Path) {
    let package = index.join("seed-dep-0.1.0");
    write(
        package.join("Cargo.toml"),
        "[package]\nname='seed-dep'\nversion='0.1.0'\nedition='2021'",
    );
    write(package.join("src/lib.rs"), "pub fn value() -> u32 { 10 }");
    write(package.join(".cargo-ok"), "{}");
    write(
        package.join(".cargo-checksum.json"),
        r#"{"package":null,"files":{}}"#,
    );
}

/// Give each checkout the same workspace crate with different source.
fn checkout(path: &Path, index: &Path, value: u32) {
    fs::create_dir_all(path.join(".git")).unwrap();
    write(
        path.join(".cargo/config.toml"),
        format!(
            "[source.crates-io]\nreplace-with='fixture'\n[source.fixture]\ndirectory={index:?}",
        ),
    );
    write(path.join("Cargo.toml"), "[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'\n[workspace]\n[dependencies]\nseed-dep='0.1.0'");
    write(
        path.join("src/lib.rs"),
        format!("pub fn value() -> u32 {{ {value} }}"),
    );
    write(
        path.join("src/main.rs"),
        r#"fn main() { println!("{}", fixture::value() + seed_dep::value()); }"#,
    );
}

/// Foreground and transient writers copy registry artifacts and build their own workspace crate.
#[test]
fn seeds_registry_for_two_checkouts() {
    let fixture = detached_fixture();
    let root = fixture.root.path();
    let home = root.join("cargo-home");
    let index = home.join("registry/src/fixture-index");
    registry(&index);
    let donor = root.join("donor");
    checkout(&donor, &index, 1);
    let slot = root.join("cargo-target-pool/slot-1");
    let cold = build(&donor, &home, &slot, "cold");
    assert!(cold.contains("Compiling seed-dep"), "{cold}");
    let writer = fixture.executable("codex", "exit 0");
    fs::rename(fixture.bin.join("systemd-run"), fixture.bin.join("manager")).unwrap();
    fixture.executable(
        "systemd-run",
        r#"
        case " $* " in *" --property=Type=notify "*) exec "${0%/*}/manager" "$@";; esac
        exit 0
    "#,
    );
    let detached = ["--unit", "fixture", "--result", "result"];
    let launch = |path: &Path, flags: &[&str]| {
        fixture
            .command(Some(&fixture.target))
            .current_dir(path)
            .env("CARGO_HOME", &home)
            .args(flags)
            .arg("--")
            .arg(&writer)
            .output()
            .unwrap()
    };
    let source = pg_worker_core::cargo_cache::try_exclusive_lease(&slot)
        .unwrap()
        .unwrap();
    let busy = launch(&donor, &[]);
    assert!(busy.status.success(), "{busy:?}");
    assert!(String::from_utf8_lossy(&busy.stderr).contains("cargo seed=cold"));
    drop(source);

    let lease = pg_worker_core::cargo_cache::try_exclusive_lease(&fixture.target)
        .unwrap()
        .unwrap();
    assert!(!launch(&donor, &detached).status.success());
    drop(lease);
    let _shared = pg_worker_core::cargo_cache::try_shared_lease(&fixture.target)
        .unwrap()
        .unwrap();
    for (i, flags) in [&[][..], &detached[..]].into_iter().enumerate() {
        let path = root.join(format!("checkout-{i}"));
        let value = 20 + i as u32;
        checkout(&path, &index, value);
        let output = launch(&path, flags);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        let start = stderr
            .lines()
            .find(|line| line.contains("cargo seed=seeded"))
            .unwrap_or_else(|| panic!("{stderr}"));
        assert!(
            start.contains("copy_seconds=") && !start.ends_with("bytes=0"),
            "{start}"
        );
        assert!(!fixture.target.join("debug/build/fixture").exists());
        let log = build(&path, &home, &fixture.target, "seeded");
        assert!(
            log.contains("Fresh seed-dep") && log.contains("Compiling fixture"),
            "{log}"
        );
        let binary = Command::new(fixture.target.join("debug/fixture"))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(binary.stdout).unwrap().trim(),
            (10 + value).to_string()
        );
        assert!(String::from_utf8_lossy(&launch(&path, flags).stderr).contains("cargo seed=cold"));
        fs::rename(&fixture.target, root.join(format!("finished-{i}"))).unwrap();
        fs::create_dir(&fixture.target).unwrap();
    }
}
