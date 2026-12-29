use pg_worker_core::cargo_run_target::acquire_run_target;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn local_registry(root: &Path, home: &Path) {
    let source = root.join("seed-dep-0.1.0");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::write(
        source.join("Cargo.toml"),
        "[package]\nname = 'seed-dep'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    fs::write(source.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }").unwrap();
    let registry = root.join("registry");
    let index = registry.join("index/se/ed");
    fs::create_dir_all(&index).unwrap();
    let archive = registry.join("seed-dep-0.1.0.crate");
    assert!(Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("seed-dep-0.1.0")
        .current_dir(root)
        .status()
        .unwrap()
        .success());
    let entry = json!({
        "name": "seed-dep", "vers": "0.1.0", "deps": [], "features": {},
        "cksum": format!("{:x}", Sha256::digest(fs::read(archive).unwrap())),
        "yanked": false
    });
    fs::write(index.join("seed-dep"), format!("{entry}\n")).unwrap();
    fs::write(
        home.join("config.toml"),
        format!(
            "[source.crates-io]\nreplace-with = 'fixture'\n[source.fixture]\nlocal-registry = {:?}\n",
            registry.to_str().unwrap()
        ),
    )
    .unwrap();
}

fn build(checkout: &Path, target: &Path, name: &str, warm: bool) {
    let output = Command::new("cargo")
        .args(["build", "--offline", "--message-format=json"])
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_BUILD_BUILD_DIR", target)
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("RUSTC_WRAPPER")
        .current_dir(checkout)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let messages: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["reason"] == "compiler-artifact")
        .collect();
    let artifact = |target| {
        messages
            .iter()
            .find(|row| row["target"]["name"] == target)
            .unwrap()
    };
    assert_eq!(artifact("seed_dep")["fresh"], warm, "{messages:?}");
    let writer = artifact("seed-fixture");
    assert_eq!(writer["fresh"], false, "{messages:?}");
    let program = Command::new(writer["executable"].as_str().unwrap())
        .output()
        .unwrap();
    assert!(program.status.success(), "{program:?}");
    assert_eq!(program.stdout, format!("{name}\n").as_bytes());
}

#[test]
fn seeding_two_clones_never_transfers_workspace_artifacts() {
    const FIXTURE: &str = "PG_TEST_CARGO_SEED_FIXTURE";
    let Some(root) = std::env::var_os(FIXTURE) else {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("cargo-home");
        fs::create_dir(&home).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "registry_seed::seeding_two_clones_never_transfers_workspace_artifacts",
            ])
            .env(FIXTURE, tmp.path())
            .env("CARGO_HOME", home)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let root = Path::new(&root);
    fs::write(
        root.join("rust-toolchain.toml"),
        include_str!("../../../../rust-toolchain.toml"),
    )
    .unwrap();
    let home = std::env::var_os("CARGO_HOME").unwrap();
    local_registry(root, Path::new(&home));
    let primary = root.join("pool-source");
    let checkout = |name: &str| {
        let path = root.join(name);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(
            path.join("Cargo.toml"),
            "[package]\nname = 'seed-fixture'\nversion = '0.0.0'\nedition = '2021'\n[dependencies]\nseed-dep = '=0.1.0'\n",
        )
        .unwrap();
        fs::write(
            path.join("src/main.rs"),
            format!("fn main() {{ assert_eq!(seed_dep::answer(), 42); println!({name:?}); }}"),
        )
        .unwrap();
        path
    };
    let first = checkout("first");
    let second = checkout("second");
    build(&first, &primary, "first", false);
    let a = acquire_run_target(&primary, "run-first", u64::MAX).unwrap();
    let b = acquire_run_target(&primary, "run-second", u64::MAX).unwrap();
    for slot in [&a, &b] {
        assert!(!slot.path.join("debug/seed-fixture").exists());
        assert!(!slot.path.join("debug/build/seed-fixture").exists());
        assert!(slot.path.join("debug/build/seed-dep").exists());
    }
    build(&first, &a.path, "first", true);
    build(&second, &b.path, "second", true);
}
