//! Fail-closed native Codex admission through the installed spawner.
use super::{resumed_record, Fixture, Value, RUN};
use std::fs;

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
    Fixture::start(true, true);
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
        assert_eq!(record["status"], "failed", "{record:#}");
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
