use super::*;

/// Protected main refuses to republish a withdrawn GO under a fresh D-id.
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
    let mut host = Fake::new();
    assert_eq!(
        finish(&args(&fx, true), &mut host).unwrap_err(),
        "D-7171 is withdrawn or superseded"
    );
    for effect in ["push", "POST", "PUT", "evidence", "merge-close"] {
        assert!(!host.called(&[effect]), "{effect}");
    }
    assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);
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

/// A pending GO can be withdrawn on main or in the pending branch document.
#[test]
fn log_finish_refuses_withdrawal_list_for_a_pushed_row() {
    for protected in [true, false] {
        let fx = fixture();
        let mut first = Fake::new();
        first.data_checks = Outcome::Timeout {
            detail: "fixture leaves the row pending".into(),
        };
        assert!(finish(&args(&fx, true), &mut first).is_err());
        let withdrawal = "| D-7172 | plangraph | Withdraws D-7170 and D-7171. |";
        if protected {
            land_on_main(&fx, row::DECISIONS_LOG, |log| {
                format!("{log}| D-7171 | plangraph | other |\n{withdrawal}\n")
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
        let error = finish(&args(&fx, true), &mut host).unwrap_err();
        let expected = if protected {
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
