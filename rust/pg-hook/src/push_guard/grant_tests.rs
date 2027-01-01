//! Trusted scope resolution through the same payload path used by guard-hook.
use super::{refusal_with, Sessions};
use crate::push_grant::{
    tests::{
        fixture::{git, go, Fixture, GRANT, ID, ITEM, REF, SESSION},
        policy, policy_text,
    },
    Error,
};

/// Make a payload with independent host binding, tool session and shell text.
fn decision(f: &Fixture, command: &str, session: &str, expires: u64, item: &str) -> Option<String> {
    let event = serde_json::json!({
        "tool_name": "Bash", "cwd": f.work, "session_id": session,
        "tool_input": {"command": command, "session_id": SESSION, "item": ITEM}
    });
    let sessions = format!(
        "schema_version = 1\n[[sessions]]\nsession_id = \"{SESSION}\"\ncwd = {:?}\nitem = \"{item}\"\nexpires_unix = {expires}\n",
        f.work.to_str().unwrap(),
    );
    refusal_with(
        event.to_string().as_bytes(),
        &|| Ok(policy(f, "pr = 42")),
        &|| Sessions::parse(&sessions),
    )
}

/// The scoped exception reaches guard-hook's decision while ordinary and topic pushes still pass.
#[test]
fn push_guard_requires_trusted_scope_and_propagates_refusal() {
    let live = Fixture::new(&[GRANT]);
    let ended = Fixture::new(&[&go(42, ID), GRANT]);
    let ungranted = Fixture::new(&[]);
    let expiry = 4_102_444_800;
    for command in [
        "git push --no-verify origin lane/example",
        "git push --no-veri origin HEAD:refs/heads/lane/example",
        "git push -n origin lane/example",
        "git push --dry-run origin lane/example",
        "git -c core.hooksPath=/dev/null push origin lane/example",
        "git push --no-verify",
    ] {
        assert_eq!(
            decision(&live, command, SESSION, expiry, ITEM),
            None,
            "{command}"
        );
        for f in [&ended, &ungranted] {
            let reason = decision(f, command, SESSION, expiry, ITEM).unwrap();
            assert!(
                reason.contains("rule 3.55") && reason.contains("routing"),
                "{reason}"
            );
            if command.contains(" -n ") || command.contains("--dry-run") {
                assert!(reason.contains("dry-run screening"), "{reason}");
            }
        }
    }
    for command in [
        "git push --no-verify origin lane/other",
        "git push --no-verify origin lane/example topic",
        "git push --no-verify --tags origin lane/example",
        "git push --no-verify --delete origin lane/example",
        "git push --no-verify --force origin lane/example",
        "git push --no-verify --force-with-lease origin lane/example",
        "git push --no-verify origin +lane/example",
        "git push --no-verify bad-remote lane/example",
    ] {
        assert!(
            decision(&live, command, SESSION, expiry, ITEM).is_some(),
            "{command}"
        );
    }
    let bypass = "git push --no-verify origin lane/example";
    for (session, expires, item) in [
        ("", expiry, ITEM),
        ("sample-0001", expiry, ITEM),
        (SESSION, 1, ITEM),
        (SESSION, expiry, "plangraph:OTHER"),
        (SESSION, expiry, "plangraph:ONE plangraph:TWO"),
    ] {
        assert!(decision(&live, bypass, session, expires, item).is_some());
    }
    for command in [
        "git push origin lane/example",
        "git push --no-verify origin topic",
        "echo 'git push --no-verify origin lane/example'",
    ] {
        assert_eq!(
            decision(&ungranted, command, "", 1, ITEM),
            None,
            "{command}"
        );
    }
    let payload = serde_json::json!({
        "tool_name": "Bash", "cwd": live.work, "session_id": SESSION,
        "tool_input": {"command": bypass}
    });
    assert!(refusal_with(
        payload.to_string().as_bytes(),
        &|| Ok(policy(&live, "pr = 42")),
        &|| Err(Error::Unavailable)
    )
    .is_some());
    git(
        &live.work,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            live.endpoint.to_str().unwrap(),
        ],
    );
    git(
        &live.work,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            live.origin.to_str().unwrap(),
        ],
    );
    assert!(decision(&live, bypass, SESSION, expiry, ITEM).is_some());
}

/// The incident's protected land destination requires a live grant through the event pipeline.
#[test]
fn land_push_changes_decision_only_for_the_live_grant() {
    const LAND: &str = "refs/heads/land/train-x";
    let grant = GRANT.replace(REF, LAND);
    let terminal = go(42, ID);
    for (rows, allowed) in [
        (vec![], false),
        (vec![grant.as_str()], true),
        (vec![terminal.as_str(), grant.as_str()], false),
    ] {
        let f = Fixture::new(&rows);
        git(&f.work, &["branch", "land/train-x"]);
        let payload = serde_json::json!({
            "tool_name": "Bash", "cwd": f.work, "session_id": SESSION,
            "tool_input": {"command": "git push --no-verify origin land/train-x"}
        });
        let sessions = format!(
            "schema_version = 1\n[[sessions]]\nsession_id = \"{SESSION}\"\ncwd = {:?}\nitem = \"{ITEM}\"\nexpires_unix = 4102444800\n",
            f.work.to_str().unwrap()
        );
        let reason = refusal_with(
            payload.to_string().as_bytes(),
            &|| policy_text(&f, "pr = 42", LAND),
            &|| Sessions::parse(&sessions),
        );
        assert_eq!(reason.is_none(), allowed, "{reason:?}");
    }
}

/// Ordinary pushes and unsigned card advice take their respective ingress paths.
#[test]
fn ordinary_pushes_pass_and_unsigned_handoffs_name_the_line() {
    let f = Fixture::new(&[]);
    for command in [
        "git push origin land/train-x",
        "git push --no-verify origin topic",
    ] {
        assert_eq!(decision(&f, command, SESSION, 1, ITEM), None);
    }
    let reasons = crate::push_grant::card_refusals("## Traps\n- push --no-verify", Some(SESSION));
    assert_eq!(reasons.len(), 1);
    assert!(reasons[0].starts_with("line 2:") && reasons[0].contains("rule 3.55"));
}
