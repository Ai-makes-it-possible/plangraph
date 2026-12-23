//! Which landings still count for the automatic close after a reversal.
use super::*;

impl Fixture {
    /// Commit decision rows where the daemon reads them from.
    pub(super) fn record(&self, rows: &str) {
        let decisions = self.source.join("DECISIONS.md");
        let mut text = fs::read_to_string(&decisions).unwrap();
        text.push_str(rows);
        fs::write(&decisions, text).unwrap();
        git(&self.source, &["commit", "-qam", "later decisions"]);
    }
}

#[test]
fn old_commits_do_not_close_a_reverted_item_again() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let key = "demo:MERGED";
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");
    fixture.reverted(key);
    // The merged-work hint still guards the claim; its audited override opens the item for work.
    let claim = |body: Value| {
        fixture
            .keeper
            .request("POST", "/v1/claim", Some(&fixture.writer), body)
    };
    let (status, refusal) = claim(json!({"key":key}));
    assert!(
        refusal.to_string().contains("force_stale"),
        "{status}: {refusal}"
    );
    let (status, claimed) = claim(json!({"key":key,"force_stale":"redo the false close"}));
    assert_eq!(status, 200, "{claimed}");
    fixture.call(
        &fixture.writer,
        "/v1/release",
        json!({"key":key,"epoch":claimed["epoch"]}),
    );

    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "refused", "{report}");
    assert!(report.to_string().contains("close_reverted"), "{report}");
    let report = fixture.automatic_close();
    assert!(report.to_string().contains("close_reverted"), "{report}");
    assert_eq!(fixture.state(key), "open");

    // Later GO rows that do not bind the old head to its pull request: a second head in the
    // explanation, no pull request, another pull request.
    let head = fixture.delivery.clone();
    let other = "0".repeat(40);
    fixture.record(&format!(
        "| D-96 | operator | GO #1 GO-HEAD {other}; the withdrawn GO-HEAD {head} stays void |\n\
         | D-97 | operator | GO GO-HEAD {head} |\n\
         | D-98 | operator | GO #7 GO-HEAD {head} |\n"
    ));
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "refused", "{report}");
    assert!(report.to_string().contains("close_reverted"), "{report}");

    // A GO row written after the reversal binds the old head.
    fixture.record(&format!("| D-99 | operator | GO #1 GO-HEAD {head} |\n"));
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");

    // After the next reversal that row is old, and only a newer landing closes the item.
    let (status, again) = fixture.revert_with(key, "D-46", "still only the spec");
    assert_eq!((status, &again["already"]), (200, &json!(false)), "{again}");
    let report = fixture.automatic_close();
    assert_eq!(fixture.state(key), "open", "{report}");
    thread::sleep(Duration::from_millis(1100));
    merge_work(&fixture.source, 2, "demo:MERGED");
    let report = fixture.automatic_close();
    assert_eq!(fixture.state(key), "done", "{report}");
    fixture.assert_verified();
}

#[test]
fn a_rehomed_item_is_not_closed_again_by_its_old_landing() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    // A second project on the same repository, where a trailer without a project counts too.
    let mirror = fixture.keeper.root.path().join("mirror");
    let repo = json!({"path":mirror,"ref":"origin/main"});
    fixture.keeper.stop();
    fixture.keeper.configure(json!({
        "repos":{"demo":&repo,"decisions":&repo,"other":&repo},
        "ci":{"demo":"none","other":"none"}
    }));
    fixture.keeper.start();
    fixture.keeper.define(json!([
        {"project":"demo","id":"BARE","title":"Bare trailer","review_tier":"none","evidence_kinds":["decision","commit"],"done_criteria":"Change is delivered","note":NOTE},
        {"project":"demo","id":"BARE-GOAL","title":"Finish","kind":"goal","depends_on":["BARE"]}
    ]));
    merge_work(&fixture.source, 2, "BARE");
    let report = fixture.automatic_close();
    assert_eq!(fixture.state("demo:BARE"), "done", "{report}");
    fixture.reverted("demo:BARE");
    fixture.keeper.post(
        "/v1/rehome",
        json!({"key":"demo:BARE","new_project":"other"}),
    );
    let report = fixture.automatic_close();
    assert_eq!(fixture.state("demo:BARE"), "open", "{report}");
    assert!(report.to_string().contains("close_reverted"), "{report}");
}
