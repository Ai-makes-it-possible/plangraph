//! The normal finish flow against an in-memory decision transport.
use super::*;
use crate::decision_ledger::Recorded;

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
