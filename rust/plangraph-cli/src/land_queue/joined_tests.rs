//! A joined pull request counts the votes of its parts.
use super::tests::fixture::{refusals, seat, Fixture};

const PASS: &str = "VERDICT: PASS\n";
const HIGH: &str = "HIGH: the guard is gone\nVERDICT: REQUEST_CHANGES\n";

/// Two parts joined into pull request 7; each closure reviews the fixture.
fn joined(
    second_path: &str,
    extra: Option<(&str, bool)>,
    reviews: &[(usize, &str, &str)],
) -> Vec<String> {
    let mut fixture = Fixture::new();
    let first = fixture.part("part-a", &[("src/a.txt", "a\n")]);
    let second = fixture.part("part-b", &[(second_path, "b\n")]);
    let head = fixture.joined(
        7,
        &[&first, &second],
        extra.map(|(path, amend)| {
            (
                path,
                amend.then_some("Resolve the join\n\nWriter: gpt-6.2-sol"),
            )
        }),
    );
    for (on, family, answer) in reviews {
        fixture.record(seat([&first, &second, &head][*on], family, answer));
    }
    let record = fixture.run(true).unwrap();
    refusals(&record, 7)
}

const BOTH: [(usize, &str, &str); 2] = [(0, "openai", PASS), (1, "openai", PASS)];

#[test]
fn the_votes_of_every_part_count_for_the_join() {
    assert!(joined("src/b.txt", None, &BOTH).is_empty());
    assert_eq!(joined("src/b.txt", None, &BOTH[..1]), ["no-vote"]);
    // A family that wrote the part casts no vote for it.
    assert_eq!(
        joined("src/b.txt", None, &[BOTH[0], (1, "claude", PASS)]),
        ["no-vote"]
    );
    // A vote on the joined head itself still counts alone.
    assert!(joined("src/b.txt", None, &[(2, "openai", PASS)]).is_empty());
}

#[test]
fn a_high_on_a_part_refuses_the_join() {
    let reviews = [BOTH[0], BOTH[1], (1, "google", HIGH)];
    assert_eq!(joined("src/b.txt", None, &reviews), ["high"]);
    let own = [(2, "openai", PASS), (0, "openai", HIGH)];
    assert_eq!(joined("src/b.txt", None, &own), ["high"]);
}

#[test]
fn work_of_its_own_leaves_the_part_votes_out() {
    for amend in [false, true] {
        let extra = Some(("src/own.txt", amend));
        assert_eq!(joined("src/b.txt", extra, &BOTH), ["no-vote"], "{amend}");
    }
}

#[test]
fn the_resolver_of_a_manual_merge_cannot_vote_on_it() {
    let extra = Some(("src/resolution.txt", true));
    assert_eq!(
        joined("src/b.txt", extra, &[(2, "openai", PASS)]),
        ["no-vote"]
    );
    assert!(joined("src/b.txt", extra, &[(2, "google", PASS)]).is_empty());
}

#[test]
fn an_unattributed_hand_resolved_merge_cannot_land_with_a_green_review() {
    let mut fixture = Fixture::new();
    let first = fixture.part("part-a", &[("src/a.txt", "a\n")]);
    let second = fixture.part("part-b", &[("src/b.txt", "b\n")]);
    let head = fixture.joined(
        7,
        &[&first, &second],
        Some(("src/resolved.txt", Some("Hand resolve"))),
    );
    fixture.review(&head, "openai", PASS);
    let record = fixture.run(true).unwrap();
    assert!(refusals(&record, 7)
        .iter()
        .any(|reason| reason == "unreadable"));
    assert!(record["pulls"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("has no identified writer"));
    assert!(fixture.calls.is_empty());
}

#[test]
fn a_gate_path_of_a_part_needs_the_sentence_of_that_part() {
    assert_eq!(joined("deploy/b.service", None, &BOTH), ["gate-sentence"]);
    let named = format!("NO-CHECK-WEAKENED: deploy/b.service\n{PASS}");
    let reviews = [BOTH[0], (1, "openai", named.as_str())];
    assert!(joined("deploy/b.service", None, &reviews).is_empty());
    // The sentence of the other part names a path its own head does not change.
    let reviews = [(0, "openai", named.as_str()), BOTH[1]];
    assert_eq!(
        joined("deploy/b.service", None, &reviews),
        ["gate-sentence"]
    );
}
