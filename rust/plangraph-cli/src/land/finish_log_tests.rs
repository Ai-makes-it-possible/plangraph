use super::*;

/// Unicode separators inside prose cannot stand in for an already published GO.
#[test]
fn log_finish_publishes_instead_of_resuming_a_go_fragment() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}example\u{2028}{row}\n")
    });
    let mut host = Fake::new();
    let report = finish(&args(&fx, true), &mut host).unwrap();
    assert!(report[0].starts_with("APPLY D-7172 GO #1347"));
    assert!(host.called(&["POST", "head=land/d7172-go-1347"]));
    assert!(host.called(&["merge-close"]));
}

/// Quoting the selected physical row cannot erase its historical merge-proof refusal.
#[test]
fn log_finish_preserves_a_quoted_physical_merge_mismatch() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    let wrong = row.replace(MERGE, PREVIOUS);
    assert_ne!(wrong, row);
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}~~~\n```\n{wrong}\n```\n~~~\n{row}\n")
    });
    let mut host = Fake::new();
    assert!(finish(&args(&fx, true), &mut host)
        .unwrap_err()
        .contains("saved GO row merge mismatch"));
    assert!(!host.called(&["merge-close"]));
}

#[test]
fn log_finish_refuses_republication_of_a_quoted_withdrawn_go() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}~~~\n{row}\n~~~\n| D-7172 | plangraph | Withdraws D-7171. |\n")
    });
    let refs = sh_git(&fx.origin, &["show-ref"]);
    let mut host = Fake::new();
    assert_eq!(
        finish(&args(&fx, true), &mut host).unwrap_err(),
        "D-7171 is withdrawn or superseded"
    );
    assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);
    assert!(!host.called(&["merge-close"]));
}

#[test]
fn log_finish_replaces_an_unreadable_pending_branch_above_its_reservation() {
    for fenced in [false, true] {
        unreadable_pending_branch(fenced);
    }
}

fn unreadable_pending_branch(fenced: bool) {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Timeout {
        detail: "leave the row pending".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    sh_git(&fx.data, &["fetch", "-q", "origin", BRANCH]);
    sh_git(&fx.data, &["switch", "-q", "--detach", "FETCH_HEAD"]);
    let path = fx.data.join(row::DECISIONS_LOG);
    let valid = fs::read_to_string(&path).unwrap();
    let altered = if fenced {
        let start = valid.find("| D-7171 |").unwrap();
        let end = valid[start..].find('\n').unwrap() + start + 1;
        format!(
            "{}~~~\n{}~~~\n{}",
            &valid[..start],
            &valid[start..end],
            &valid[end..]
        )
    } else {
        format!("{valid}~~~\n")
    };
    fs::write(path, altered).unwrap();
    sh_git(&fx.data, &["commit", "-qam", "break the pending document"]);
    sh_git(
        &fx.data,
        &["push", "-q", "origin", &format!("HEAD:{BRANCH}")],
    );
    let broken = sh_git(&fx.origin, &["rev-parse", &format!("refs/heads/{BRANCH}")]);
    let mut retry = Fake::new();
    let report = finish(&args(&fx, true), &mut retry).unwrap();
    assert!(report[0].starts_with("APPLY D-7172 GO #1347"));
    assert!(retry.called(&["POST", "head=land/d7172-go-1347"]));
    assert!(!retry.called(&["PATCH"]));
    assert_eq!(
        sh_git(&fx.origin, &["rev-parse", &format!("refs/heads/{BRANCH}")]),
        broken
    );
}

/// A new note cannot restore a withdrawn GO, while a different head can be approved.
#[test]
fn log_finish_refuses_withdrawal_list_without_a_correction() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!(
            "{log}{}\n| D-7172 | plangraph | Withdraws D-7170 and D-7171. |\n",
            row.replace("11:52Z", "11:51Z")
        )
    });
    let refs = sh_git(&fx.origin, &["show-ref"]);
    let mut retry = args(&fx, true);
    retry.note = Some("rollout verified again".into());
    retry.by = "another operator".into();
    let mut host = Fake::new();
    assert_eq!(
        finish(&retry, &mut host).unwrap_err(),
        "D-7171 is withdrawn or superseded"
    );
    for effect in ["push", "POST", "PUT", "evidence", "merge-close"] {
        assert!(!host.called(&[effect]), "{effect}");
    }
    assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);

    land_on_main(&fx, row::DECISIONS_LOG, |log| log.replace(HEAD, PREVIOUS));
    let report = finish(&retry, &mut host).unwrap();
    assert!(report[0].starts_with("APPLY D-7173 GO #1347"));
    assert!(report[1].contains(&format!("GO-HEAD {HEAD}")));
    assert!(host.called(&["push"]));
    assert!(host.called(&["merge-close"]));
}

/// Changed CI evidence can produce a corrected GO after withdrawal of the old proof.
#[test]
fn log_finish_can_publish_changed_evidence_after_withdrawal() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}{row}\n| D-7172 | plangraph | Withdraws D-7171. |\n")
    });
    let mut host = Fake::new();
    host.run.id += 1;
    let report = finish(&args(&fx, true), &mut host).unwrap();
    assert!(report[0].starts_with("APPLY D-7173 GO #1347"));
    assert!(report[1].contains(&format!("CI {} green", host.run.id)));
    assert!(host.called(&["merge-close"]));
}

/// Selection prefers the active correction to a retired row with different merge proof.
#[test]
fn log_finish_uses_the_active_correction() {
    let fx = fixture();
    let correction = format!("GO #1347 GO-HEAD {HEAD} merged as {MERGE} (CI 47488100687 green)");
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!(
            "{log}| D-7171 | plangraph | GO #1347 GO-HEAD {HEAD} merged as {PREVIOUS} (CI 1 green) |\n\
             | D-7172 | plangraph | Withdraws D-7170 and D-7171. |\n\
             | D-7173 | plangraph | {correction} |\n"
        )
    });
    let mut host = Fake::new();
    let report = finish(&args(&fx, true), &mut host).unwrap();
    assert!(report[0].starts_with("APPLY D-7173 GO #1347"));
    assert!(host.called(&["go-row", "check", &correction]));
    assert!(host.called(&["merge-close"]));
    assert!(!host.called(&["push"]));
}

/// Protected main can withdraw a pending GO by ID before its row is merged.
#[test]
fn log_finish_refuses_withdrawn_pending_go_without_a_row_on_main() {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Timeout {
        detail: "fixture leaves the row pending".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    assert!(first.called(&["POST", "head=land/d7171-go-1347"]));
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}| D-7172 | plangraph | Withdraws D-7171. |\n")
    });
    let refs = sh_git(&fx.origin, &["show-ref"]);
    let mut retry = Fake::new();
    retry.open_pr = Some((BRANCH, 894));
    let result = finish(&args(&fx, true), &mut retry);
    assert_eq!(result.unwrap_err(), "D-7171 is withdrawn or superseded");
    for effect in ["push", "POST", "PUT", "PATCH", "evidence", "merge-close"] {
        assert!(!retry.called(&[effect]), "{effect}");
    }
    assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);
}

/// A withdrawal applies to the GO on either branch and permits renumbering an unrelated collision.
#[test]
fn log_finish_resolves_withdrawal_list_for_a_pushed_row() {
    for (on_main, unrelated) in [(true, true), (true, false), (false, false)] {
        let fx = fixture();
        let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
        let row = preview[1].strip_prefix("row: ").unwrap();
        let mut first = Fake::new();
        first.data_checks = Outcome::Timeout {
            detail: "fixture leaves the row pending".into(),
        };
        assert!(finish(&args(&fx, true), &mut first).is_err());
        let withdrawal = "| D-7172 | plangraph | Withdraws D-7170 and D-7171. |";
        if on_main {
            land_on_main(&fx, row::DECISIONS_LOG, |log| {
                let retired_row = if unrelated {
                    "| D-7171 | plangraph | other |"
                } else {
                    row
                };
                format!("{log}{retired_row}\n{withdrawal}\n")
            });
        } else {
            sh_git(&fx.data, &["fetch", "-q", "origin", BRANCH]);
            sh_git(&fx.data, &["switch", "-q", "--detach", "FETCH_HEAD"]);
            let path = fx.data.join(row::DECISIONS_LOG);
            let log = fs::read_to_string(&path).unwrap();
            fs::write(path, format!("{log}{withdrawal}\n")).unwrap();
            sh_git(&fx.data, &["commit", "-qam", "Withdraw pending GO"]);
            sh_git(
                &fx.data,
                &["push", "-q", "origin", &format!("HEAD:{BRANCH}")],
            );
        }
        let refs = sh_git(&fx.origin, &["show-ref"]);
        let mut host = Fake::new();
        if unrelated {
            host.open_pr = Some((BRANCH, 893));
            let report = finish(&args(&fx, true), &mut host).unwrap();
            assert!(report[0].starts_with("APPLY D-7173 GO #1347"));
            assert!(host.called(&["POST", "head=land/d7173-go-1347"]));
            assert!(host.called(&["PATCH", "repos/o/router-data/pulls/893", "state=closed"]));
            continue;
        }
        let error = finish(&args(&fx, true), &mut host).unwrap_err();
        let expected = if on_main {
            "D-7171 is withdrawn or superseded"
        } else {
            "carries no GO row"
        };
        assert!(error.contains(expected), "{error}");
        for effect in ["push", "POST", "PUT", "evidence", "merge-close"] {
            assert!(!host.called(&[effect]), "{effect}");
        }
        assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);
    }
}

#[test]
fn log_finish_resumes_physical_go_with_unicode_in_why() {
    let fx = fixture();
    let preview = finish(&args(&fx, false), &mut Fake::new()).unwrap();
    let row = preview[1].strip_prefix("row: ").unwrap();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}{row} fixture | First\u{2028}Second |\n")
    });
    let mut host = Fake::new();
    let result = finish(&args(&fx, true), &mut host).unwrap();
    assert!(result[0].starts_with("APPLY D-7171 GO #1347"));
    assert!(!host.called(&["POST", "head=land/d7172-go-1347"]));
    assert!(host.called(&["merge-close"]));
}
