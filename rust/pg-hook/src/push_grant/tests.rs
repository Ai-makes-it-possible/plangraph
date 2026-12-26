use super::{authority::Authority, live, Scope, SCOPE};
use pg_worker_core::git_test_support::command;
use std::{fs, path::Path};

const OWNER: &str = "writer-fixture";
const REF: &str = "refs/heads/lane/fixture";
const ITEM: &str = "plangraph:FIXTURE-LANE";
const ID: &str = "D-41";
const LOG: &str = "router/docs/decisions-log.md";

/// The branch lookup uses this workspace after launcher identity has been resolved.
fn push_scope(reference: &str) -> Scope<'_> {
    Scope::Push {
        reference,
        workspace: Path::new("."),
    }
}

/// A scoped grant row, with the same fields and time prefix as the routing ledger.
fn grant(item: &str) -> String {
    format!(
        "| {ID} | plangraph | (16:50Z, date -u) One push grant (rule 3.55, D-6356) for the plangraph lane ref {REF}, owner {OWNER}, {item}, {SCOPE}. | router |"
    )
}

/// A positive GO row with optional explicit scope.
fn go(scope: &str) -> String {
    format!(
        "| D-42 | plangraph | (17:40Z, date -u) GO #1080 plangraph ({scope}) at GO-HEAD {:040x}, on reviewer-fixture's GO-REQ. | router |",
        42
    )
}

/// A grant requires an issuing row, literal scope and one owner.
#[test]
fn only_an_issuing_row_grants_the_exact_ref_and_owner() {
    let row = grant(ITEM);
    for scope in [push_scope(REF), Scope::Decision(ID)] {
        let matched = live(&row, "plangraph", OWNER, scope).unwrap();
        assert_eq!((matched.reference, matched.item), (REF, ITEM));
    }
    let batch = grant(&format!("Batch 8 ({ITEM})"));
    assert!(live(&batch, "plangraph", OWNER, push_scope(REF)).is_some());
    for (log, owner, scope) in [
        (row.clone(), "", push_scope(REF)),
        (row.clone(), "stranger", push_scope(REF)),
        (
            row.clone(),
            OWNER,
            push_scope("refs/heads/lane/fixture-extra"),
        ),
        (row.clone(), OWNER, Scope::Decision("D-4")),
        (
            row.replace("One push grant", "Discussed one push grant"),
            OWNER,
            push_scope(REF),
        ),
        (row.replace(SCOPE, "for all pushes"), OWNER, push_scope(REF)),
        (grant("Batch 8 (pending details)"), OWNER, push_scope(REF)),
        (
            grant("plangraph:FIXTURE-LANE and plangraph:OTHER"),
            OWNER,
            push_scope(REF),
        ),
        (format!("```markdown\n{row}\n```"), OWNER, push_scope(REF)),
        (
            format!("{row}\n{}", row.replace(ID, "D-40")),
            OWNER,
            Scope::Decision(ID),
        ),
    ] {
        assert!(live(&log, "plangraph", owner, scope).is_none(), "{log}");
    }
}

/// Newer GO rows end their own grant and any grant they might have ended.
#[test]
fn go_ends_a_grant_by_ref_item_decision_or_pr() {
    let row = grant(ITEM);
    for marker in [REF, ITEM, ID, "Batch 8: pending details"] {
        let go = go(marker);
        for scope in [push_scope(REF), Scope::Decision(ID)] {
            assert!(live(&format!("{go}\n{row}"), "plangraph", OWNER, scope).is_none());
            assert!(live(&format!("{row}\n{go}"), "plangraph", OWNER, scope).is_some());
        }
    }
    let with_pr = grant(&format!("{ITEM}, PR #1080"));
    let pr_go = go("PR bound by the grant");
    assert!(live(
        &format!("{pr_go}\n{with_pr}"),
        "plangraph",
        OWNER,
        push_scope(REF)
    )
    .is_none());
    for unrelated in [
        go("refs/heads/lane/fixture-extra"),
        go("plangraph:OTHER"),
        go("grant D-410"),
        go(REF).replace("GO #", "NO GO #"),
        go(REF).replace("| plangraph |", "| other |"),
    ] {
        assert!(live(
            &format!("{unrelated}\n{row}"),
            "plangraph",
            OWNER,
            push_scope(REF)
        )
        .is_some());
    }
}

/// Set up committed fixture data without contacting a production remote.
fn git(root: &Path, args: &[&str]) {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Read the immutable log and require the configured tracking ref to agree with live main.
#[test]
fn shared_lookup_reads_only_the_committed_current_routing_log() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let remote_url = remote.path().to_str().unwrap();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(data.path(), &["init", "-q", "-b", "main"]);
    git(data.path(), &["remote", "add", "origin", remote_url]);
    let path = data.path().join(LOG);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let grant = grant(ITEM);
    fs::write(&path, &grant).unwrap();
    git(data.path(), &["add", LOG]);
    git(data.path(), &["commit", "-qm", "grant"]);
    git(data.path(), &["push", "-q", "origin", "main"]);
    let authority = Authority {
        repo: data.path().to_owned(),
        remote: remote_url.to_owned(),
        project: "plangraph".into(),
    };
    let check = |scope| authority.lookup(OWNER, scope, Some(ITEM));
    assert_eq!(check(push_scope(REF)).as_deref(), Some(REF));
    assert_eq!(
        authority
            .lookup(OWNER, Scope::Decision(ID), None)
            .as_deref(),
        Some(REF)
    );
    assert!(authority
        .lookup(OWNER, push_scope(REF), Some("plangraph:OTHER"))
        .is_none());

    let ended = format!("{}\n{grant}", go(ITEM));
    fs::write(&path, ended).unwrap();
    assert_eq!(check(push_scope(REF)).as_deref(), Some(REF));
    git(data.path(), &["commit", "-qam", "GO"]);
    // Supply the new object directly to origin while the tracking ref remains stale.
    git(data.path(), &["push", "-q", remote_url, "main"]);
    assert!(check(push_scope(REF)).is_none());
    git(data.path(), &["fetch", "-q", "origin"]);
    fs::write(&path, &grant).unwrap();
    assert!(check(Scope::Decision(ID)).is_none());

    git(data.path(), &["rm", "-f", LOG]);
    git(data.path(), &["commit", "-qm", "remove log"]);
    git(data.path(), &["push", "-q", "origin", "main"]);
    assert!(check(push_scope(REF)).is_none());
}
