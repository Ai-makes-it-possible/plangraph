use super::*;

fn head(number: u64) -> String {
    format!("{number:040x}")
}

#[test]
fn checks_of_another_commit_than_the_listed_head_are_not_used() {
    let mut world = World::new();
    world.accept(HEAD);
    world.github.pulls[0]["head"]["nodes"][0]["commit"]["oid"] = json!(BASE);
    expect(&world, "unknown", json!("check runs"));
}

#[test]
fn the_newest_report_counts_whatever_its_kind() {
    let mut world = World::new();
    world.accept(HEAD);
    let check = |conclusion: &str, at: &str| {
        json!({"__typename":"CheckRun","databaseId":900,"name":"ci-gate","status":"COMPLETED",
            "conclusion":conclusion,"startedAt":at,"completedAt":at})
    };
    let status = |state: &str, at: &str| json!({"__typename":"StatusContext","context":"ci-gate","state":state,"createdAt":at});
    let (early, late) = ("2026-12-02T01:00:00Z", "2026-12-02T02:00:00Z");
    world.checks(json!([check("FAILURE", early), status("SUCCESS", late)]));
    expect(&world, "decision_missing", Value::Null);
    world.checks(json!([check("SUCCESS", early), status("FAILURE", late)]));
    expect(&world, "check_failed", json!("ci-gate"));
    world.checks(json!([status("FAILURE", early), check("SUCCESS", late)]));
    expect(&world, "decision_missing", Value::Null);
}

#[test]
fn sixty_open_pull_requests_need_at_most_ten_requests() {
    let mut world = World::new();
    world.github.pulls.clear();
    for number in 1..=60 {
        world.open(number, &head(number));
        let index = number as usize - 1;
        // Every head has more than one page of checks.
        world.rollup(index, contexts(json!([passed(1, "first")]), Some("100")));
        world.github.further.insert(
            (head(number), "100".into()),
            contexts(json!([failed(101, "last")]), None),
        );
    }
    world.github.queue = (101..=250)
        .map(|number| json!({"position":number - 100,"pullRequest":{"number":number}}))
        .collect();
    world.github.queue[149]["pullRequest"]["number"] = json!(60);
    let rows = world.rows();
    let requests = world.github.requests.lock().unwrap().len();
    assert!(requests <= 10, "{requests} requests");
    assert_eq!(rows.len(), 60);
    assert_eq!(rows[0]["detail"], "last");
    assert_eq!(rows[58]["waits_for"], "check_failed");
    assert_eq!(rows[59]["waits_for"], "in_queue");
    assert_eq!(rows[59]["queue_position"], 150);
}

#[test]
fn checks_are_read_to_the_last_page() {
    let mut world = World::new();
    world.accept(HEAD);
    world.rollup(0, contexts(json!([passed(1, "a")]), Some("100")));
    for (after, next, report) in [
        ("100", Some("200"), passed(2, "b")),
        ("200", None, failed(3, "c")),
    ] {
        world
            .github
            .further
            .insert((HEAD.into(), after.into()), contexts(json!([report]), next));
    }
    expect(&world, "check_failed", json!("c"));
}

#[test]
fn a_merge_queue_answer_without_the_expected_form_is_an_error() {
    for answer in [
        json!({"data":{"repository":{"mergeQueue":null}}}),
        json!({"data":{"repository":{"mergeQueue":{}}}}),
        json!({"data":{"repository":{"mergeQueue":{"entries":{"nodes":[]}}}}}),
        json!({"data":{"repository":{"mergeQueue":{"entries":{
            "nodes":[],"pageInfo":{"hasNextPage":true,"endCursor":null}}}}}}),
        json!({"errors":[{"message":"x"}],"data":{"repository":{"mergeQueue":{"entries":{
            "nodes":[],"pageInfo":{"hasNextPage":false}}}}}}),
    ] {
        let mut github = Recorded {
            queue_answer: Some(answer.clone()),
            ..Recorded::default()
        };
        assert!(merge_queue(&mut github, SLUG).is_err(), "{answer}");
        let mut world = World::new();
        world.github.queue_answer = Some(answer);
        expect(&world, "unknown", json!("merge queue"));
    }
}

#[test]
fn a_list_node_without_the_expected_form_fails_the_list() {
    for (field, value) in [
        ("headRefOid", json!("short")),
        ("isDraft", Value::Null),
        ("mergeable", json!("MAYBE")),
    ] {
        let mut world = World::new();
        world.set(field, value);
        assert!(open_pulls(&mut world.github, SLUG).is_err(), "{field}");
    }
}

#[test]
fn a_broken_record_only_concerns_the_pull_request_it_names() {
    let (second, third, fourth) = (head(2), head(3), head(4));
    let mut world = World::new();
    world.open(2, &second);
    world.open(3, &third);
    world.open(4, &fourth);
    world.accept(HEAD);
    world.accept(&fourth);
    // Cut off while naming the second head, and another run of the accepted fourth one.
    world.raw_record("run-cut", &format!("{{\"head_sha\":\"{second}\",\"revi"));
    world.raw_record("run-cut-accepted", &format!("{{\"head_sha\":\"{fourth}\""));
    world.record(
        "run-undated",
        json!({"repo":SLUG,"head_sha":third,"reviews":[{"head":third,"verdict":"ACCEPT","head_acceptance":
            {"head":third,"seat_runs":["run-seat"]}}]}),
    );
    world.raw_record("run-noise", "not json");
    world.raw_record("run-array", "[]");
    let listing = world.listing();
    let waits: Vec<_> = listing
        .rows
        .iter()
        .map(|row| (row["waits_for"].clone(), row["detail"].clone()))
        .collect();
    let decision = (json!("decision_missing"), Value::Null);
    let unknown = (json!("unknown"), json!("review records"));
    assert_eq!(
        waits,
        [decision.clone(), unknown.clone(), unknown, decision]
    );
    assert_eq!(listing.skipped, 5);
}

#[test]
fn a_queued_check_run_is_not_the_newest_for_want_of_a_time() {
    let mut world = World::new();
    world.accept(HEAD);
    let run = |id: u64, status: &str, conclusion: Value, done: Value| {
        json!({"__typename":"CheckRun","databaseId":id,"name":"ci-gate","status":status,
            "conclusion":conclusion,"startedAt":done,"completedAt":done,
            "checkSuite":{"createdAt":"2026-12-02T00:00:00Z"}})
    };
    let queued = |id| run(id, "QUEUED", Value::Null, Value::Null);
    let done = json!("2026-12-02T01:00:00Z");
    let finished = run(2, "COMPLETED", json!("SUCCESS"), done);
    let mut earlier = queued(1);
    earlier["checkSuite"]["createdAt"] = json!("2026-12-01T00:00:00Z");
    for checks in [json!([earlier, finished]), json!([finished, earlier])] {
        world.checks(checks);
        expect(&world, "decision_missing", Value::Null);
    }
    // A later queued run of that name is the newer one.
    world.checks(json!([finished, queued(3)]));
    expect(&world, "checks_running", json!("0 of 1"));
    // Against a commit status a queued run stands at the time of its check suite.
    let status = |state: &str, at: &str| json!({"__typename":"StatusContext","context":"ci-gate","state":state,"createdAt":at});
    world.checks(json!([
        queued(3),
        status("SUCCESS", "2026-12-02T00:30:00Z")
    ]));
    expect(&world, "decision_missing", Value::Null);
    world.checks(json!([
        queued(3),
        status("FAILURE", "2026-12-01T23:00:00Z")
    ]));
    expect(&world, "checks_running", json!("0 of 1"));
}

#[test]
fn only_the_heads_an_error_names_lose_their_further_checks() {
    let mut world = World::new();
    world.open(2, &head(2));
    world.open(3, &head(3));
    for (index, oid) in [HEAD.to_owned(), head(2), head(3)].iter().enumerate() {
        world.accept(oid);
        world.rollup(index, contexts(json!([passed(1, "a")]), Some("100")));
        world.github.further.insert(
            (oid.clone(), "100".into()),
            contexts(json!([passed(2, "b")]), None),
        );
    }
    let waits = |world: &World| -> Vec<String> {
        world
            .rows()
            .iter()
            .map(|row| row["waits_for"].as_str().unwrap().to_owned())
            .collect()
    };
    let (ready, lost) = ("decision_missing", "unknown");
    world.github.further_errors =
        Some(json!([{"message":"x","path":["repository","c1","statusCheckRollup"]}]));
    assert_eq!(waits(&world), [ready, lost, ready]);
    for errors in [
        json!([{"message":"x"}]),
        json!([{"message":"x","path":["repository","c1"]},{"message":"y"}]),
        json!([{"message":"x","path":["repository"]}]),
    ] {
        world.github.further_errors = Some(errors);
        assert_eq!(waits(&world), [lost, lost, lost]);
    }
    world.github.further_errors = None;
    world
        .github
        .further
        .insert((head(3), "100".into()), Value::Null);
    assert_eq!(waits(&world), [ready, ready, lost]);
}

#[test]
fn the_body_adds_its_items_when_older_commits_are_not_read() {
    let mut world = World::new();
    world.set("body", json!("Plan-Item: plangraph:OLDER-ONE\n"));
    let history = |total: u64| {
        json!({"totalCount":total,"nodes":[
            {"commit":{"message":"Change\n\nPlan-Item: plangraph:NEWER-ONE\n"}}]})
    };
    let warnings = |world: &World| {
        document(Ok(world.listing()), None, SLUG, "2026-12-01T00:00:00Z")["warnings"].clone()
    };
    world.set("history", history(101));
    assert_eq!(
        world.rows()[0]["items"],
        json!(["plangraph:NEWER-ONE", "plangraph:OLDER-ONE"])
    );
    assert_eq!(
        warnings(&world),
        json!([{"code":"incomplete_items","number":1}])
    );
    // At 100 commits all of them were read.
    world.set("history", history(100));
    assert_eq!(world.rows()[0]["items"], json!(["plangraph:NEWER-ONE"]));
    assert_eq!(warnings(&world), json!([]));
}

#[test]
fn a_damaged_record_is_charged_by_its_head_sha_alone() {
    let (second, third) = (head(2), head(3));
    let mut world = World::new();
    world.open(2, &second);
    world.open(3, &third);
    // Cut off after naming two other listed heads in other fields.
    world.raw_record(
        "run-cut",
        &format!("{{\"base_sha\":\"{HEAD}\",\"head_sha\":\"{second}\",\"prompt\":\"{third}"),
    );
    // A receipt without a time, on a record of another commit.
    world.record(
        "run-undated",
        json!({"repo":SLUG,"head_sha":BASE,"reviews":[{"head":third,"verdict":"ACCEPT",
            "head_acceptance":{"head":third,"seat_runs":["run-seat"]}}]}),
    );
    let listing = world.listing();
    let waits: Vec<_> = listing
        .rows
        .iter()
        .map(|row| row["waits_for"].as_str().unwrap())
        .collect();
    assert_eq!(waits, ["review_missing", "unknown", "review_missing"]);
    assert_eq!(listing.skipped, 2);
}

#[test]
fn check_runs_of_one_name_are_ordered_by_suite_then_start_then_number() {
    let mut world = World::new();
    world.accept(HEAD);
    let run = |id: Option<u64>, suite: &str, started: Option<&str>, conclusion: Option<&str>| {
        let status = if conclusion.is_some() {
            "COMPLETED"
        } else {
            "QUEUED"
        };
        json!({"__typename":"CheckRun","databaseId":id,"name":"ci-gate","status":status,
            "conclusion":conclusion,"startedAt":started,"completedAt":conclusion.and(started),
            "checkSuite":{"createdAt":suite}})
    };
    let (first, second) = ("2026-12-02T00:00:00Z", "2026-12-02T01:00:00Z");
    let (early, late) = (Some("2026-12-02T02:00:00Z"), Some("2026-12-02T03:00:00Z"));
    let (red, green) = (Some("FAILURE"), Some("SUCCESS"));
    let ready = ("decision_missing", Value::Null);
    let waiting = ("checks_running", json!("0 of 1"));
    for (older, newer, expected) in [
        // The later suite, whatever the numbers say.
        (
            run(Some(9), first, early, red),
            run(Some(2), second, late, green),
            &ready,
        ),
        // A run without a number counts.
        (
            run(Some(5), first, early, red),
            run(None, second, late, green),
            &ready,
        ),
        // A queued run of an earlier suite is over.
        (
            run(Some(7), first, None, None),
            run(Some(3), second, late, green),
            &ready,
        ),
        // The attempt that waits in the same suite.
        (
            run(Some(8), second, late, green),
            run(Some(4), second, None, None),
            &waiting,
        ),
        // Else the later start, and last the number.
        (
            run(Some(9), second, early, red),
            run(Some(2), second, late, green),
            &ready,
        ),
        (
            run(None, second, late, red),
            run(Some(1), second, late, green),
            &ready,
        ),
    ] {
        for checks in [json!([older, newer]), json!([newer, older])] {
            world.checks(checks.clone());
            let (code, detail) = expected.clone();
            assert_eq!(world.waits(), (code.to_owned(), detail), "{checks}");
        }
    }
}
