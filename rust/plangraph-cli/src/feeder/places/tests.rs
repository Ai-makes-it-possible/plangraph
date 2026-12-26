//! Which records of writers on this computer are read as unreadable.

use super::super::{places, Env};

/// Valid JSON without a field its reader needs is as unreadable as a torn file.
#[test]
fn a_record_without_a_needed_field_is_unreadable() {
    let run = ".local/state/plangraph/runs/run-a/record.json";
    let session = ".local/state/routing/launch/sessions/hand.json";
    for (path, record, unreadable) in [
        (run, r#"{"run_id":"run-a","status":"running"}"#, false),
        (run, r#"{"status":"running"}"#, true),
        (run, r#"{"run_id":"run-a"}"#, true),
        (run, "[]", true),
        (
            session,
            r#"{"name":"writer","session_name":"hand","host":"a"}"#,
            false,
        ),
        (session, r#"{"name":"router"}"#, false),
        (session, r#"{"name":"writer","session_name":"hand"}"#, true),
        (session, r#"{"name":"writer","host":"a"}"#, true),
        (session, r#"{"session_name":"hand","host":"a"}"#, true),
        (
            session,
            r#"{"role":"writer","session_name":"hand","host":"a"}"#,
            true,
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, record).unwrap();
        let said = places::records_unreadable(&Env::new(), home.path()).is_some();
        assert_eq!(said, unreadable, "{record}");
    }
}

/// Name the torn file within the launcher sessions directory.
#[test]
fn an_unreadable_launcher_session_names_its_file() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::new();
    let sessions = super::lanes::sessions_dir(home.path(), &env);
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("fixture-session.json"), "{torn").unwrap();
    assert_eq!(
        places::records_unreadable(&env, home.path()).as_deref(),
        Some("launcher session record \"fixture-session.json\": invalid_json")
    );
}
