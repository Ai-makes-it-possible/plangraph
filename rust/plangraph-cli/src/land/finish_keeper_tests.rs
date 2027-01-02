//! The normal finish flow against an in-memory decision transport.
use super::*;
use crate::decision_ledger::Recorded;

/// A new note cannot restore a withdrawn imported GO, while a different head can be approved.
#[test]
fn keeper_finish_refuses_to_republish_an_imported_withdrawn_go() {
    let fx = fixture();
    let mut host = Fake::new();
    let preview = finish_keeper(
        &args(&fx, false),
        &mut host,
        || Ok(LOG.into()),
        |_, _, _| panic!("Keeper preview attempted to publish a GO"),
    )
    .unwrap();
    let cell = preview[1]
        .strip_prefix("cell: ")
        .unwrap()
        .replace("11:52Z", "11:51Z");
    let document = format!(
        "{LOG}| D-7171 | plangraph | {cell} |\n\
         | D-7172 | plangraph | Withdraws D-7170 and D-7171. |\n"
    );
    let mut retry = args(&fx, true);
    retry.note = Some("rollout verified again".into());
    retry.by = "another operator".into();
    assert_eq!(
        finish_keeper(
            &retry,
            &mut host,
            || Ok(document.clone()),
            |_, _, _| panic!("Keeper finish attempted to republish a withdrawn GO"),
        )
        .unwrap_err(),
        "D-7171 is withdrawn or superseded"
    );
    assert!(!host.called(&["evidence"]));
    assert!(!host.called(&["merge-close"]));

    let report = finish_keeper(
        &retry,
        &mut host,
        || Ok(document.replace(HEAD, PREVIOUS)),
        |_, _, cell| {
            assert!(cell.contains(&format!("GO-HEAD {HEAD}")));
            Ok(Recorded { id: 7173, seq: 42 })
        },
    )
    .unwrap();
    assert_eq!(report[0], "D-7173 in the Keeper seq 42");
    assert!(host.called(&["merge-close"]));
}

/// A withdrawn GO with incorrect merge proof gives way to its active replacement.
#[test]
fn keeper_finish_reuses_the_correction_to_a_withdrawn_go() {
    let fx = fixture();
    let stale = format!("GO #1347 GO-HEAD {HEAD} merged as {PREVIOUS} (CI 1 green)");
    let corrected = format!("GO #1347 GO-HEAD {HEAD} merged as {MERGE} (CI 47488100687 green)");
    // Put the withdrawn row first so it would win the existing binding preference.
    let document = format!(
        "{LOG}| D-8000 | plangraph | {stale} |\n\
         | D-8001 | plangraph | Withdraws D-7999 and D-08000. |\n\
         | D-8002 | plangraph | {corrected} |\n\
         ```markdown\n| D-8003 | plangraph | Withdraws D-8002. |\n```\n"
    );
    for apply in [false, true] {
        let mut host = Fake::new();
        let result = finish_keeper(
            &args(&fx, apply),
            &mut host,
            || Ok(document.clone()),
            |_, _, _| panic!("Keeper finish attempted to publish another GO"),
        )
        .unwrap();
        assert!(result[0].contains("D-8002 GO #1347 already in the Keeper"));
        assert!(host.called(&["go-row", "check", &corrected]));
        assert_eq!(host.called(&["merge-close"]), apply);
    }

    let withdrawn = format!(
        "{LOG}| D-8000 | plangraph | {stale} |\n\
         | D-8001 | plangraph | Withdraws D-8000. |\n"
    );
    let mut host = Fake::new();
    let refusal = finish_keeper(
        &args(&fx, true),
        &mut host,
        || Ok(withdrawn),
        |_, _, _| Ok(Recorded { id: 8000, seq: 42 }),
    )
    .unwrap_err();
    assert_eq!(refusal, "D-8000 is withdrawn or superseded");
    assert!(!host.called(&["merge-close"]));
}

/// Preview writes nothing, apply records the GO, and restart uses the stored identity.
#[test]
fn keeper_finish_previews_applies_and_reuses_the_published_row() {
    let fx = fixture();
    let refs = sh_git(&fx.origin, &["show-ref"]);
    let mut host = Fake::new();
    let mut finish_args = args(&fx, false);
    let preview = finish_keeper(
        &finish_args,
        &mut host,
        || Ok(LOG.into()),
        |_, _, _| panic!("Keeper preview attempted to publish a GO"),
    )
    .unwrap();
    assert!(preview[0].starts_with("DRY-RUN GO #1347 via Keeper"));
    assert!(!host.called(&["merge-close"]));

    finish_args.apply = true;
    let mut document = LOG.to_owned();
    let result = finish_keeper(
        &finish_args,
        &mut host,
        || Ok(LOG.into()),
        |project, by, cell| {
            assert_eq!(project, "plangraph");
            assert_eq!(by, finish_args.by);
            assert!(cell.contains(&format!("GO #1347 GO-HEAD {HEAD} merged as {MERGE}")));
            document = row::insert_row(LOG, &row::table_row(8000, project, cell))?;
            Ok(Recorded { id: 8000, seq: 42 })
        },
    )
    .unwrap();
    assert_eq!(result[0], "D-8000 in the Keeper seq 42");
    assert!(host.called(&["merge-close"]));
    for apply in [false, true] {
        finish_args.apply = apply;
        let result = finish_keeper(
            &finish_args,
            &mut host,
            || Ok(document.clone()),
            |_, _, _| panic!("Keeper finish attempted to publish a second GO"),
        )
        .unwrap();
        assert!(result[0].contains("D-8000 GO #1347 already in the Keeper"));
    }
    assert_eq!(sh_git(&fx.origin, &["show-ref"]), refs);
}

/// Neither finish source can reuse a row or prepare a replacement from a broken log.
#[test]
fn land_train_finish_duplicate_guard_refuses_unclosed_fences() {
    let fx = fixture();
    let f = args(&fx, true);
    let cell = format!("GO #1347 GO-HEAD {HEAD} merged as {MERGE} (CI 47488100687 green)");
    let row = row::table_row(7171, "plangraph", &cell);
    for (line, log) in crate::decision_ledger::open_fence_positions(&row) {
        let error = format!("unclosed code fence in decision log at line {line}");
        let mut host = Fake::new();
        let landed = super::read_landed(&f, &mut host, false).unwrap();
        assert_eq!(
            super::resume::log_stage(&f, &mut host, &landed, &log, CHANGES)
                .err()
                .as_deref(),
            Some(error.as_str())
        );
        assert_eq!(
            finish_keeper(
                &f,
                &mut host,
                || Ok(log.clone()),
                |_, _, _| Err("duplicate write attempted".into()),
            )
            .unwrap_err(),
            error
        );
        assert!(!host.called(&["merge-close"]));
    }
}
