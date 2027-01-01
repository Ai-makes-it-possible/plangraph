//! Scope and lifecycle through the production committed reader and card policy.
use super::{card::card_refusals_with, Authority, Error, Scope};
#[path = "../../tests/push_grant_fixture/mod.rs"]
pub(crate) mod fixture;
use fixture::{go, Fixture, GRANT, ID, ITEM, MULTI, REF, SESSION};
use std::time::{Duration, Instant};

/// Give the synthetic routing checkout and legacy lifecycle to the real evaluator.
pub(crate) fn policy(f: &Fixture, lifecycle: &str) -> Authority {
    policy_text(f, lifecycle, REF).unwrap()
}

/// Parse the same strict schema used by the host-owned loader.
pub(crate) fn policy_text(
    f: &Fixture,
    lifecycle: &str,
    reference: &str,
) -> Result<Authority, Error> {
    Authority::parse(&format!(
        "schema_version = 1\ndata_repo = {:?}\nremote_url = {:?}\npush_url = {:?}\nproject = \"plangraph\"\n\
         [[legacy_bindings]]\ngrant_id = \"{ID}\"\nref = \"{reference}\"\nitem = \"{ITEM}\"\n{lifecycle}\n",
        f.data.to_str().unwrap(),
        f.origin.to_str().unwrap(),
        f.endpoint.to_str().unwrap(),
    ))
}

/// Exercise exact inputs against one verified, current snapshot.
fn decide(f: &Fixture, reference: &str, item: &str, session: &str) -> Result<(), Error> {
    policy(f, "pr = 42").check(
        Scope {
            reference,
            item,
            session,
        },
        Instant::now() + Duration::from_secs(5),
    )
}

/// A working-file edit cannot change the committed grant, and stale main cannot authorize.
#[test]
fn push_grant_matches_scoped_committed_row() {
    let f = Fixture::new(&[GRANT]);
    let args = ["check", "--ref", REF, "--item", ITEM, "--session", SESSION].map(str::to_owned);
    let command = || super::cli_result(&args, || Ok(policy(&f, "pr = 42")));
    assert_eq!(command(), (0, "rule 3.55: grant active".into()));
    assert_eq!(decide(&f, REF, ITEM, SESSION), Ok(()));
    for (reference, item, session) in [
        ("refs/heads/lane/other", ITEM, SESSION),
        (REF, "plangraph:OTHER", SESSION),
        (REF, "other:EXAMPLE", SESSION),
        (REF, ITEM, "sample-0001"),
    ] {
        assert!(matches!(
            decide(&f, reference, item, session),
            Err(Error::Refused(_))
        ));
    }
    f.write(&[&go(42, ID), GRANT]);
    assert_eq!(decide(&f, REF, ITEM, SESSION), Ok(()));
    f.commit();
    f.point("refs/heads/main", &f.origin);
    assert_eq!(decide(&f, REF, ITEM, SESSION), Err(Error::Unavailable));
    assert_eq!(
        command(),
        (
            3,
            "rule 3.55: routing authority unavailable; ask routing to verify the snapshot".into()
        )
    );
    f.point("refs/remotes/origin/main", &f.data);
    assert_eq!(
        command(),
        (
            2,
            "rule 3.55: push refused; ask routing for a scoped grant (no live scoped grant)".into()
        )
    );
    assert!(matches!(
        decide(&f, REF, ITEM, SESSION),
        Err(Error::Refused(_))
    ));
}

/// Only a newer positive GO can end a grant, and uncertain records cannot authorize.
#[test]
fn push_grant_refuses_terminal_or_unproven_lifecycle() {
    let newer = go(42, ID);
    let unrelated = go(99, "D-6399");
    let malformed = newer.replace(fixture::HEAD, "1234567");
    let no_go = newer.replace(") GO #", ") NO GO #");
    let pr_only = newer.replace(&format!(" under the push grant {ID} and rule 3.58"), "");
    let ambiguous = GRANT.replace(ID, "D-6401").replace(
        "lane item plangraph:EXAMPLE",
        "Batch 8 (some items in prose, plan items in the commit trailers)",
    );
    let contradictory = GRANT.replace(ID, "D-6401");
    let wrong_project = GRANT.replace("| plangraph |", "| other |");
    for (rows, live) in [
        (vec![unrelated.as_str(), GRANT], true),
        (vec![no_go.as_str(), GRANT], true),
        (vec![GRANT, newer.as_str()], true),
        (vec![newer.as_str(), GRANT], false),
        (vec![pr_only.as_str(), GRANT], false),
        (vec![malformed.as_str(), GRANT], false),
        (vec![GRANT, GRANT], false),
        (vec![contradictory.as_str(), GRANT], false),
        (vec![ambiguous.as_str(), GRANT], false),
        (vec![wrong_project.as_str()], false),
        (vec![MULTI], false),
        (vec![], false),
    ] {
        let f = Fixture::new(&rows);
        assert_eq!(decide(&f, REF, ITEM, SESSION).is_ok(), live, "{rows:?}");
    }
    let f = Fixture::new(&[&newer, GRANT]);
    for lifecycle in [
        "",
        "pre_pr = false",
        "pr = 42\npre_pr = true",
        "pr = 42\nqueue = true",
    ] {
        assert!(policy_text(&f, lifecycle, REF).is_err(), "{lifecycle}");
    }
    let queue_id = "D-7200";
    let queue = Fixture::new(&[&GRANT.replace(ID, queue_id)]);
    let wire = format!(
        "schema_version = 1\ndata_repo = {:?}\nremote_url = {:?}\nproject = \"plangraph\"\n\
         [[legacy_bindings]]\ngrant_id = \"{queue_id}\"\nref = \"{REF}\"\nitem = \"{ITEM}\"\npr = 42\n",
        queue.data.to_str().unwrap(), queue.origin.to_str().unwrap()
    );
    let args = ["check", "--ref", REF, "--item", ITEM, "--session", SESSION].map(str::to_owned);
    assert_eq!(super::cli_result(&args, || Authority::parse(&wire)), (2, "rule 3.55: push refused; ask routing for a scoped grant (grant is outside the legacy lifecycle)".into()));
    let scope = Scope {
        reference: REF,
        item: ITEM,
        session: SESSION,
    };
    assert!(policy(&f, "pre_pr = true")
        .check(scope, Instant::now() + Duration::from_secs(5))
        .is_err());
    assert_eq!(
        policy(&f, "pr = 42").check(scope, Instant::now()),
        Err(Error::Unavailable)
    );
}

/// Same-line grants must be live for the card's session, including in Traps.
#[test]
fn handoff_card_accepts_only_a_live_same_line_grant() {
    let f = Fixture::new(&[GRANT]);
    let card = "## Planned\n- normal push\n## Traps\n- push --no-verify D-6374\n";
    assert!(card_refusals_with(card, Some(SESSION), || Ok(policy(&f, "pr = 42"))).is_empty());
    for text in [
        card.replace(" --no-verify D-6374", " --no-verify\n- D-6374"),
        card.replace(" --no-verify", " --force"),
        card.replace(" --no-verify", " --no-verify origin lane/other"),
        card.replace("D-6374", "D-6374 D-6377"),
    ] {
        let reasons = card_refusals_with(&text, Some(SESSION), || Ok(policy(&f, "pr = 42")));
        assert!(
            reasons.iter().any(|reason| reason.contains("line 4:")),
            "{reasons:?}"
        );
    }
    assert_eq!(
        card_refusals_with(card, Some("sample-0001"), || Ok(policy(&f, "pr = 42"))).len(),
        1
    );
    let terminated = Fixture::new(&[&go(42, ID), GRANT]);
    assert_eq!(
        card_refusals_with(card, Some(SESSION), || Ok(policy(&terminated, "pr = 42"))).len(),
        1
    );
}

/// Historical compact entries and pipes in evidence cannot erase a separate live grant.
#[test]
fn irregular_history_preserves_only_unambiguous_authority() {
    let compact = "| D-7010 | plangraph | (12:01Z, date -u) Historical note. |";
    let extra = "| D-7009 | other | (12:00Z, date -u) Note. | writer | a | b |";
    let f = Fixture::new(&[compact, extra, GRANT]);
    assert_eq!(decide(&f, REF, ITEM, SESSION), Ok(()));
    let end = go(42, ID).replace(" | fixture | fixture |", " |");
    let extra_go = go(42, ID).replace(" | fixture | fixture |", " | fixture | a | b |");
    let truncated = GRANT.replace(" | fixture | fixture |", " |");
    let split = GRANT.replace(" | fixture | fixture |", " | fixture | a | b |");
    for rows in [
        vec![end.as_str(), GRANT],
        vec![extra_go.as_str(), GRANT],
        vec![truncated.as_str()],
        vec![split.as_str()],
        vec![compact, extra, split.as_str(), GRANT],
    ] {
        let f = Fixture::new(&rows);
        assert!(matches!(
            decide(&f, REF, ITEM, SESSION),
            Err(Error::Refused(_))
        ));
    }
}
