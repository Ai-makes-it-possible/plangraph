//! Fail-closed native Codex admission through the installed spawner.
use super::{resumed_record, Fixture, Value, RUN};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    time::{Duration, Instant},
};

/// Wait for the finished resume and for its supervisor to release ownership.
pub(super) fn resumed_record_with_timeout(
    fixture: &Fixture,
    number: u64,
    timeout: Duration,
) -> Value {
    let deadline = Instant::now() + timeout;
    let supervisor = fixture.directory.join("writer-supervisor.lock");
    loop {
        let row = fixture.record();
        if row["ended"].is_number()
            && row["resume_number"] == number
            && pg_worker_core::lockfile::try_lock(&supervisor)
                .unwrap()
                .is_some()
        {
            return row;
        }
        assert!(Instant::now() < deadline, "{row:#}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Use only synthetic files for the Keeper profile and its rotated target.
pub(super) fn prepare_site(home: &Path) {
    let site = home.join(".config/plangraph");
    fs::create_dir_all(&site).unwrap();
    fs::write(
        site.join("site.toml"),
        "[keeper.profiles.reader]\ntoken_file = '~/reader-selection'\n",
    )
    .unwrap();
    for name in ["reader-v1", "reader-v2"] {
        fs::write(home.join(name), b"synthetic credential\n").unwrap();
    }
    symlink(home.join("reader-v1"), home.join("reader-selection")).unwrap();
}

/// Confirm the preflight's actual read refusal, rather than a fixture exit failure.
pub(super) fn assert_denial_refusal(record: &Value) {
    assert_eq!(record["status"], "refused", "{record:#}");
    assert!(
        record
            .to_string()
            .contains("Codex did not refuse the credential read denial probe"),
        "{record:#}"
    );
}

/// A readable private stand-in stops an opted-in fresh model before it can open.
#[test]
fn fresh_writer_refuses_readable_denial_marker() {
    Fixture::start(true, true, false);
}

/// A bad orphan policy is rejected at preparation, before any base refresh or turn.
#[test]
fn fresh_writer_stops_on_inconsistent_binding() {
    Fixture::start(true, false, true);
}

pub(super) fn write_invalid_binding(home: &Path) {
    let directory = home.join("state/native_read_denial");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join(RUN), "[]").unwrap();
}

pub(super) fn assert_fresh_binding_refusal(fixture: &Fixture, record: &Value) {
    assert_eq!(record["status"], "refused", "{record:#}");
    assert!(record["reason"]
        .as_str()
        .unwrap()
        .contains("binding is missing or inconsistent"));
    assert_eq!(record["manifest"]["try_count"], 1);
    for name in ["model-starts", "read-denial-proofs"] {
        assert!(!fixture.root.path().join(name).exists());
    }
}

/// The saved binding still stops a model started by a separate CLI without the opt-in.
#[test]
fn resumed_writer_refuses_readable_denial_marker_without_opt_in() {
    let fixture = Fixture::with_read_denial(true);
    fs::write(fixture.root.path().join("ineffective-read-denial"), []).unwrap();
    let ack = fixture.resume(&fixture.request());
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_denial_refusal(&resumed_record(&fixture));
    assert_eq!(
        fs::read(fixture.root.path().join("model-starts")).unwrap(),
        b"x"
    );
    assert_eq!(
        fs::read(fixture.root.path().join("read-denial-proofs")).unwrap(),
        b"xx"
    );
}

/// An enabled run cannot fall back to a legacy profile after its policy is lost or changed.
#[test]
fn resumed_writer_refuses_lost_or_changed_denial_binding() {
    for missing in [true, false] {
        let fixture = Fixture::with_read_denial(true);
        let binding = fixture
            .root
            .path()
            .join("state/native_read_denial")
            .join(RUN);
        if missing {
            fs::remove_file(binding).unwrap();
        } else {
            fs::write(binding, "[]").unwrap();
        }
        let ack = fixture.resume(&fixture.request());
        assert_eq!(ack["ok"], true, "{ack:#}");
        let record = resumed_record(&fixture);
        assert_eq!(record["status"], "refused", "{record:#}");
        assert!(
            record
                .to_string()
                .contains("binding is missing or inconsistent"),
            "{record:#}"
        );
        assert_eq!(
            fs::read(fixture.root.path().join("model-starts")).unwrap(),
            b"x"
        );
        assert_eq!(
            fs::read(fixture.root.path().join("read-denial-proofs")).unwrap(),
            b"x"
        );
    }
}

/// Rotate the Keeper symlink during the synthetic probe, after the launch profile was built.
#[test]
fn resumed_writer_refuses_keeper_rotation_before_model_start() {
    let fixture = Fixture::with_read_denial(true);
    let home = fixture.root.path();
    fs::write(home.join("rotate-during-probe"), []).unwrap();
    let before = fixture.record();
    assert_eq!(fixture.resume(&fixture.request())["ok"], true);
    let refused = resumed_record(&fixture);
    assert_eq!(refused["status"], "refused", "{refused:#}");
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .contains("credential denial paths changed"));
    assert_eq!(refused["final_head"], before["final_head"]);
    assert_eq!(fs::read(home.join("read-denial-proofs")).unwrap(), b"xx");
    assert_eq!(fs::read(home.join("model-starts")).unwrap(), b"x");
    assert_eq!(
        fs::read_link(home.join("reader-selection")).unwrap(),
        home.join("reader-v2")
    );
}

/// Exhaust the normal retry budget, then explicitly resume the same session after recovery.
#[test]
#[ignore = "uses the production 14-minute retry schedule; run explicitly"]
fn exhausted_read_probe_resumes_after_outage() {
    let fixture = Fixture::with_read_denial(true);
    let home = fixture.root.path();
    let outage = home.join("read-probe-outage");
    fs::write(&outage, []).unwrap();
    let before = fixture.record();
    let ack = fixture.resume(&fixture.request());
    assert_eq!(ack["ok"], true, "{ack:#}");
    let failed = resumed_record_with_timeout(&fixture, 1, Duration::from_secs(960));
    assert_eq!(failed["status"], "failed", "{failed:#}");
    assert_eq!(failed["result"], "BLOCKED", "{failed:#}");
    assert!(failed["reason"]
        .as_str()
        .unwrap()
        .starts_with("preflight_probe_unavailable:"));
    assert_eq!(failed["final_head"], before["final_head"]);
    assert_eq!(fs::read(home.join("read-denial-proofs")).unwrap(), b"xxxxx");
    assert_eq!(fs::read(home.join("model-starts")).unwrap(), b"x");
    fs::remove_file(outage).unwrap();
    fs::write(home.join("read-denial-proofs"), b"x").unwrap();
    let ack = fixture.resume(&fixture.request());
    assert_eq!(ack["ok"], true, "{ack:#}");
    let recovered = resumed_record_with_timeout(&fixture, 2, Duration::from_secs(30));
    assert_eq!(recovered["status"], "completed", "{recovered:#}");
    assert_eq!(recovered["resume_number"], 2);
    assert_eq!(recovered["session_id"], before["session_id"]);
    assert_eq!(fs::read(home.join("model-starts")).unwrap(), b"xx");
}

/// Keep saved-outage admission covered in the regular suite's three-minute budget.
#[test]
fn resume_local_admits_a_saved_probe_outage() {
    let fixture = Fixture::with_read_denial(true);
    let mut ended = fixture.record();
    ended["status"] = "failed".into();
    ended["result"] = "BLOCKED".into();
    ended["exit_code"] = 9.into();
    ended["reason"] = "preflight_probe_unavailable: synthetic outage".into();
    fs::write(fixture.directory.join("record.json"), ended.to_string()).unwrap();
    let ack = fixture.resume(&fixture.request());
    assert_eq!(ack["ok"], true, "{ack:#}");
    let recovered = resumed_record(&fixture);
    assert_eq!(recovered["status"], "completed", "{recovered:#}");
    assert_eq!(recovered["session_id"], ended["session_id"]);
    assert_eq!(
        fs::read(fixture.root.path().join("model-starts")).unwrap(),
        b"xx"
    );
}
