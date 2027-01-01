//! The one env builder decides every Cargo start of the four callers: a lease target, the host's
//! jobs and incremental mode, a place in the queue, or a clear refusal.
use pg_worker_core::{
    cargo_caller_env::{plan, slots, Caller, Facts, Plan, Refusal},
    rust_build::RustBuild,
};
use std::path::Path;

fn facts() -> Facts {
    Facts {
        mem_available_gb: 20,
        io_full_avg60: 0.0,
        free_gb: 200,
        host_drive_free_gb: Some(100),
        upload_running: false,
        cores: 72,
        running: 1,
        cap_gb: Some(80),
    }
}

fn args(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

fn decide(caller: Caller, text: &str, facts: &Facts) -> Result<Plan, Refusal> {
    plan(
        caller,
        &args(text),
        Path::new("/srv/fixture/lease"),
        facts,
        &RustBuild::defaults(),
    )
}

fn value<'a>(plan: &'a Plan, key: &str) -> Option<&'a str> {
    plan.env
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

/// Every caller gets the leased target, the host's jobs and incremental mode and the cap.
#[test]
fn each_caller_gets_the_lease_target_and_the_hosts_settings() {
    for caller in [
        Caller::HandClone,
        Caller::SpawnerRun,
        Caller::Reader,
        Caller::Upload,
    ] {
        let plan = decide(caller, "check -p pg-spawnd", &facts()).unwrap();
        assert_eq!(value(&plan, "CARGO_TARGET_DIR"), Some("/srv/fixture/lease"));
        assert!(value(&plan, "CARGO_BUILD_JOBS")
            .is_some_and(|jobs| jobs.parse::<usize>().unwrap() >= 1));
        assert_eq!(
            value(&plan, "CARGO_INCREMENTAL"),
            Some(RustBuild::defaults().incremental_flag())
        );
        assert_eq!(value(&plan, "PLANGRAPH_CARGO_TARGET_CAP_GB"), Some("80"));
        assert_eq!(plan.class, if caller == Caller::Upload { 0 } else { 99 });
    }
}

/// An upload goes before every lane build, and a running upload keeps the builds at three.
#[test]
fn an_upload_is_first_and_keeps_the_builds_at_three() {
    let mut busy = facts();
    busy.mem_available_gb = 30;
    assert_eq!(slots(&busy), 6);
    busy.upload_running = true;
    assert_eq!(slots(&busy), 3);
    assert_eq!(decide(Caller::Upload, "clippy", &busy).unwrap().class, 0);
    assert_eq!(decide(Caller::Reader, "clippy", &busy).unwrap().class, 99);
}

/// A disk that waits on itself halves the builds at once, never below one.
#[test]
fn an_overloaded_disk_halves_the_builds() {
    let mut loaded = facts();
    assert_eq!(slots(&loaded), 4);
    loaded.io_full_avg60 = 40.0;
    assert_eq!(slots(&loaded), 2);
    loaded.mem_available_gb = 2;
    assert_eq!(slots(&loaded), 1);
}

/// A full drive refuses the build for every caller, the drive of the host included.
#[test]
fn too_little_room_is_a_clear_refusal() {
    let mut full = facts();
    full.free_gb = 24;
    for caller in [
        Caller::HandClone,
        Caller::SpawnerRun,
        Caller::Reader,
        Caller::Upload,
    ] {
        assert_eq!(
            decide(caller, "build", &full),
            Err(Refusal::DiskFloor {
                free_gb: 24,
                needed_gb: 25
            })
        );
    }
    let mut host = facts();
    host.host_drive_free_gb = Some(14);
    assert_eq!(
        decide(Caller::SpawnerRun, "build", &host),
        Err(Refusal::DiskFloor {
            free_gb: 14,
            needed_gb: 20
        })
    );
}

/// A hand clone may not compile the tests of whole packages; one named test program is fine.
#[test]
fn a_hand_clone_is_refused_whole_package_test_builds() {
    assert_eq!(
        decide(Caller::HandClone, "test -p pg-spawnd", &facts()),
        Err(Refusal::WholePackageTests)
    );
    assert_eq!(
        decide(Caller::HandClone, "test --workspace", &facts()),
        Err(Refusal::WholePackageTests)
    );
    assert!(decide(
        Caller::HandClone,
        "test -p pg-spawnd --test fleet_launch_parity",
        &facts()
    )
    .is_ok());
    assert!(decide(Caller::HandClone, "test -p pg-spawnd --lib", &facts()).is_ok());
    assert!(decide(Caller::Reader, "test -p pg-spawnd", &facts()).is_ok());
}
