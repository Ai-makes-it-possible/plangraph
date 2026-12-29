use super::*;
use std::{
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixDatagram},
    },
    time::{Duration, Instant},
};

/// Occupy only seed preparation, leaving the writer's shared lease available.
fn hold_seed_lock(target: &Path) -> fs::File {
    let dir = fs::File::open(target).unwrap();
    // SAFETY: the fixture keeps the directory descriptor open to hold the flock.
    assert_eq!(
        unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    dir
}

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

/// Give donors registry records with missing or oversized library output.
fn misleading_donors(pool: &Path, index: &Path) {
    let source = index.join("seed-dep-0.1.0/src/lib.rs");
    let dep = format!("out: {}\n", source.to_str().unwrap().replace(' ', "\\ "));
    for (slot, bytes) in [("slot-0", 0), ("slot-1", 3 << 30)] {
        let unit = pool.join(slot).join("debug/build/misleading-ab/bc");
        for file in [
            "lib-misleading",
            "lib-misleading.json",
            "dep-lib-misleading",
            "invoked.timestamp",
        ] {
            write(unit.join("fingerprint").join(file), "fixture");
        }
        write(unit.join("out/misleading-bc.d"), &dep);
        if bytes != 0 {
            fs::File::create_new(unit.join("out/libmisleading-bc.rlib"))
                .unwrap()
                .set_len(bytes)
                .unwrap();
        }
    }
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
    let mut fixture = detached_fixture();
    let root = fixture.root.path();
    let mount = root.join("build");
    fixture.target = mount.join("plangraph/cargo-target");
    fs::create_dir_all(&fixture.target).unwrap();
    let state = root.join("spawner");
    let home = root.join("cargo home");
    let index = home.join("registry/src/fixture-index");
    registry(&index);
    let donor = root.join("donor");
    checkout(&donor, &index, 1);
    let pool = mount.join("relocated-pool");
    fs::create_dir(&pool).unwrap();
    std::os::unix::fs::symlink(&pool, mount.join("plangraph/cargo-target-pool")).unwrap();
    let slot = pool.join("slot-3");
    let cold = build(&donor, &home, &slot, "cold");
    assert!(cold.contains("Compiling seed-dep"), "{cold}");
    misleading_donors(&pool, &index);
    let writer = fixture.executable(
        "codex",
        r#"
        printf '%s' "$CARGO_HOME" > "$HOME/harness-cargo-home"
        if [ "${1-}" = wait ]; then /bin/sleep 2; fi
    "#,
    );
    let socket = UnixDatagram::bind(root.join("ready.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    fs::rename(fixture.bin.join("systemd-run"), fixture.bin.join("manager")).unwrap();
    fixture.executable(
        "systemd-run",
        r#"
        case " $* " in *" --property=Type=notify "*) ;; *) exit 2;; esac
        case " $* " in *" --property=TimeoutStartSec=60s "*) ;; *) exit 2;; esac
        exec /usr/bin/env -i HOME="$HOME" CARGO_HOME="$HOME/manager-cargo" \
            FIXTURE_MARKER="$HOME/spawned" \
            NOTIFY_SOCKET="$HOME/ready.sock" PG_TEST_BUILD_MOUNT="$HOME/build" \
            PG_TEST_BUILD_SPACE="$PG_TEST_BUILD_SPACE" "${0%/*}/manager" "$@"
    "#,
    );
    let detached = ["--unit", "fixture", "--result", "result"];
    let command = |path: &Path, flags: &[&str]| {
        let mut cmd = fixture.command(Some(&fixture.target));
        cmd.current_dir(path)
            .env("CARGO_HOME", &home)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PG_TEST_BUILD_SPACE", "8589934592:21474836480")
            .env("PLANGRAPH_BUILD_DRIVE_POLICY", "ordered:6")
            .args(flags)
            .arg("--")
            .arg(&writer);
        cmd
    };
    let launch = |path: &Path, flags: &[&str]| command(path, flags).output().unwrap();
    let source = pg_worker_core::cargo_cache::try_exclusive_lease(&slot)
        .unwrap()
        .unwrap();
    let busy = launch(&donor, &[]);
    assert!(busy.status.success(), "{busy:?}");
    assert!(String::from_utf8_lossy(&busy.stderr).contains("cargo seed=cold"));

    let lease = pg_worker_core::cargo_cache::try_exclusive_lease(&fixture.target)
        .unwrap()
        .unwrap();
    assert!(!launch(&donor, &detached).status.success());
    socket.set_nonblocking(true).unwrap();
    let mut datagram = [0; 32];
    assert_eq!(
        socket.recv(&mut datagram).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
    drop(lease);
    let child = command(&donor, &detached)
        .arg("wait")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let size = socket.recv(&mut datagram).unwrap();
    assert_eq!(&datagram[..size], b"READY=1");
    assert!(
        pg_worker_core::cargo_cache::try_exclusive_lease(&fixture.target)
            .unwrap()
            .is_none()
    );
    assert!(fs::read_dir(state.join("runs"))
        .unwrap()
        .flatten()
        .any(|entry| {
            let Ok(data) = fs::read(entry.path().join("record.json")) else {
                return false;
            };
            let run: Value = serde_json::from_slice(&data).unwrap();
            run["status"] == "running" && run["external_child"]["pid"].is_number()
        }));
    assert!(child.wait_with_output().unwrap().status.success());
    drop(source);

    // A writer already staging can share the ordinary lease with a new cold writer.
    let destination = hold_seed_lock(&fixture.target);
    let concurrent = launch(&donor, &[]);
    assert!(concurrent.status.success(), "{concurrent:?}");
    assert!(String::from_utf8_lossy(&concurrent.stderr).contains("cargo seed=cold"));
    assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
    drop(destination);

    // Admission accepts a drive exactly at either configured floor. Seeding has zero headroom.
    for (space, percent) in [
        ("6442450944:21474836480", None),
        ("8589934592:21474836480", Some("40")),
    ] {
        let mut cmd = command(&donor, &[]);
        cmd.env("PG_TEST_BUILD_SPACE", space);
        if let Some(percent) = percent {
            cmd.env("PLANGRAPH_DISK_MIN_FREE_PERCENT", percent);
        }
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("cargo seed=cold"));
        assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
    }
    let _shared = pg_worker_core::cargo_cache::try_shared_lease(&fixture.target)
        .unwrap()
        .unwrap();
    for (i, flags) in [&[][..], &detached[..]].into_iter().enumerate() {
        let path = root.join(format!("checkout-{i}"));
        let value = 20 + i as u32;
        checkout(&path, &index, value);
        let inode = fs::metadata(&fixture.target).unwrap().ino();
        let output = launch(&path, flags);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        if !flags.is_empty() {
            let size = socket.recv(&mut datagram).unwrap();
            assert_eq!(&datagram[..size], b"READY=1");
        }
        let start = stderr
            .lines()
            .find(|line| line.contains("cargo seed=seeded"))
            .unwrap_or_else(|| panic!("{stderr}"));
        assert!(
            start.contains("copy_seconds=") && !start.ends_with("bytes=0"),
            "{start}"
        );
        assert_eq!(fs::metadata(&fixture.target).unwrap().ino(), inode);
        assert_eq!(
            fs::read_to_string(root.join("harness-cargo-home")).unwrap(),
            home.to_str().unwrap()
        );
        assert!(!fixture.target.join("debug/build/fixture").exists());
        assert!(!fixture.target.join("debug/build/misleading-ab").exists());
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
        let destination = hold_seed_lock(&fixture.target);
        assert!(String::from_utf8_lossy(&launch(&path, flags).stderr).contains("cargo seed=warm"));
        drop(destination);
        fs::rename(&fixture.target, root.join(format!("finished-{i}"))).unwrap();
        fs::create_dir(&fixture.target).unwrap();
    }
}
