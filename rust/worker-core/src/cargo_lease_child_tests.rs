//! A native child process holds the Cargo lease the way a native Cargo command does.
use super::*;
use crate::cargo_cache::{try_exclusive_lease, writer_lease};
use std::{
    any::Any,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const TARGET: &str = "PG_TEST_LEASE_CHILD_TARGET";
const EXCLUSIVE: &str = "PG_TEST_LEASE_CHILD_EXCLUSIVE";

/// The child's body, inert in a normal test run: hold the lease until standard input closes.
#[test]
fn lease_child_process() {
    let Some(target) = std::env::var_os(TARGET).map(PathBuf::from) else {
        return;
    };
    let _lease: Box<dyn Any> = if std::env::var_os(EXCLUSIVE).is_some() {
        Box::new(try_exclusive_lease(&target).unwrap().unwrap())
    } else {
        Box::new(writer_lease(&target).unwrap())
    };
    println!("lease-held");
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

/// Start the child and return once it holds the lease.
fn holder(target: &Path, exclusive: bool) -> Child {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg(format!("{module}::lease_child_process"))
        .args(["--exact", "--nocapture"])
        .env(TARGET, target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if exclusive {
        command.env(EXCLUSIVE, "1");
    }
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
    assert!(
        lines.any(|line| line.unwrap().contains("lease-held")),
        "the child ended without the lease"
    );
    child
}

/// End the child's command: closing its input lets it return and drop the lease.
fn finish(mut child: Child) {
    drop(child.stdin.take());
    // Read the rest of the output so the child never writes into a closed pipe.
    assert!(child.wait_with_output().unwrap().status.success());
}

#[test]
fn a_child_holds_the_lease_for_its_command_only_and_is_named_while_it_does() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    fs::create_dir(&checkout).unwrap();
    let target = root.path().join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), [0; 128]).unwrap();
    let pin = crate::cargo_build_target::Placement::legacy(target.clone());

    let child = holder(&target, false);
    assert!(try_exclusive_lease(&target).unwrap().is_none());
    let refusal = pre_push_cargo_with_cap(&checkout, &pin, 64)
        .unwrap_err()
        .to_string();
    assert!(
        refusal.contains(&format!("holder pid {})", child.id())),
        "{refusal}"
    );
    assert!(target.join("artifact").is_file());

    // Between two commands the trim takes the lease.
    finish(child);
    assert!(try_exclusive_lease(&target).unwrap().is_some());

    // A cancelled command strands no lease.
    let mut cancelled = holder(&target, false);
    cancelled.kill().unwrap();
    cancelled.wait().unwrap();
    assert!(try_exclusive_lease(&target).unwrap().is_some());
}

#[test]
fn a_command_refused_by_a_live_reclaim_names_its_pid() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("cargo-target");
    fs::create_dir(&target).unwrap();

    let child = holder(&target, true);
    let Err(refusal) = writer_lease(&target) else {
        panic!("the reclaim holds it");
    };
    assert_eq!(refusal.kind(), io::ErrorKind::WouldBlock);
    let refusal = refusal.to_string();
    assert!(
        refusal.contains("shared cache is being reclaimed"),
        "{refusal}"
    );
    assert!(
        refusal.contains(&format!("holder pid {})", child.id())),
        "{refusal}"
    );
    finish(child);
    writer_lease(&target).unwrap();
}
