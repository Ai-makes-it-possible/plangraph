use super::*;
use pg_worker_core::review_split::{
    evaluate_review_join, plan_review_parts, MeasuredPatch, ReviewPart,
};

/// A second call of one review gives up while the first holds it. Another review runs.
#[test]
fn a_held_review_refuses_a_second_dispatch_and_frees_on_drop() {
    let state = tempfile::tempdir().unwrap();
    let lock = |review| lock_review(state.path(), review, false, Duration::from_millis(50));
    let held = lock("one").unwrap_or_else(|_| panic!("free review"));
    let Err(refused) = lock("one") else {
        panic!("a held review was locked twice");
    };
    assert_eq!(
        refused.into_error_data().message,
        "another dispatch of this review is running"
    );
    assert!(lock("two").is_ok());
    drop(held);
    assert!(lock("one").is_ok());
}

#[test]
fn fixround_missing_part_verdict_advances_to_the_next_eligible_leg() {
    let state = tempfile::tempdir().unwrap();
    let limits = ReviewLimits::from_policy(&Value::Null, &Value::Null);
    let files = [MeasuredPatch {
        paths: vec!["sample.rs".into()],
        bytes: b"@@ -0,0 +1 @@\n+fixture\n".to_vec(),
        item: None,
        generated: false,
        omitted: false,
    }];
    let scopes = ScopePlan {
        plan: plan_review_parts(
            &"a".repeat(40),
            &"b".repeat(40),
            &files,
            limits,
            &Value::Null,
            "",
            false,
            false,
        )
        .unwrap(),
        limits,
        policy: Value::Null,
        inline: true,
        reused: vec![],
        covered: Default::default(),
        spare: false,
    };
    let first = json!({"id":"mimo-v2.6-pro"});
    let next = json!({"id":"next"});
    let route = json!({"legs":[{"id":"earlier"},first,next]});
    let mut latest = json!({"status":"completed","exit_code":0,
        "stdout_tail":"VERDICT:", "attempts":[{"leg":first}]});
    assert_eq!(
        next_leg(
            state.path(),
            &route,
            &first,
            Some(&latest),
            &scopes,
            0,
            true
        ),
        Some(&next)
    );
    assert!(next_leg(
        state.path(),
        &route,
        &first,
        Some(&latest),
        &scopes,
        0,
        false
    )
    .is_none());
    latest["stdout_tail"] = json!("VERDICT: PASS\n");
    assert_eq!(
        next_leg(
            state.path(),
            &route,
            &first,
            Some(&latest),
            &scopes,
            0,
            true
        ),
        Some(&first)
    );
}

/// A part dispatcher never queues inside admission. Pinned routes also bound unlisted legs.
#[test]
fn seat_policy_bounds_unlisted_pinned_legs_and_disables_queue_wait() {
    let route = json!({
        "legs":[{"id":"configured"},{"id":"unlisted"}],
        "seat_admission":{"legs":{"configured":3},"queue_wait_seconds":45,"poll_seconds":2}
    });

    assert_eq!(
        seat_policy(&route, true),
        json!({"legs":{"configured":3,"unlisted":1},"queue_wait_seconds":0,"poll_seconds":2})
    );
    assert_eq!(
        seat_policy(&route, false),
        json!({"legs":{"configured":3},"queue_wait_seconds":0,"poll_seconds":2})
    );
}

/// What names a saved review, and what a saved seat of an excluded family still does.
#[test]
fn a_head_counts_every_saved_seat_and_an_excluded_dissent_blocks() {
    let head = "b".repeat(40);
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: "a".repeat(40),
        head: head.clone(),
        parts: [None, Some("integration".to_owned())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![format!("src/{index}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    };
    let key = |checkout: &str, prompt: &str, item: &str, manifest: &ReviewManifest| {
        let args = json!({"card":{"item_key":item,"review_checkout":checkout},"prompt":prompt});
        review_identity(
            args.as_object().unwrap(),
            Path::new("/nonexistent"),
            manifest,
        )
    };
    let mut next_head = manifest.clone();
    next_head.head = "c".repeat(40);
    let mut other_parts = manifest.clone();
    other_parts.parts[0].digest = "patch-other".into();
    let same = key("/one", "review", "demo:A", &manifest);
    for (other, equal) in [
        (key("/two", "review harder", "demo:A", &manifest), true),
        (key("/one", "review", "demo:B", &manifest), false),
        (key("/one", "review", "demo:A", &next_head), false),
        (key("/one", "review", "demo:A", &other_parts), false),
    ] {
        assert_eq!(other == same, equal);
    }

    let muse = ("opencode-go-muse-ember", "muse");
    let deepseek = ("opencode-go-deepseek-v4-flash", "deepseek");
    let dissent = "FINDING: HIGH src/0.rs:1 - fixture\nVERDICT: PASS";
    for (answer, excluded, muse_read, verdict) in [
        ("VERDICT: PASS", None, true, SeatVerdict::Pass),
        ("VERDICT: PASS", Some("muse"), false, SeatVerdict::Pass),
        (dissent, Some("muse"), true, SeatVerdict::RequestChanges),
    ] {
        let excluded: Vec<String> = excluded.into_iter().map(str::to_owned).collect();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(state.path().join("review-parts")).unwrap();
        let seat = |run: usize, index: usize, (leg, family): (&str, &str), answer: &str| {
            let id = format!("run-{run:032x}");
            let record = json!({"run_id":id,"role":"review","status":"completed","exit_code":0,
                "head_sha":head,"served_family":family,"served_model":"fixture",
                "witness_kind":"response-side-gateway-call-log",
                "chosen_leg":{"id":leg,"family":family},
                "review_group":{"index":index+1,"head":head,"manifest_digest":manifest.digest(),
                    "patch_digest":manifest.parts[index].digest},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: src/0.rs\nTEST-GAMING: no\n{answer}\n")});
            let directory = state.path().join("runs").join(&id);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("record.json"), record.to_string()).unwrap();
            Attempt {
                id,
                dispatched: 0,
                failure: None,
                parameter_refused: false,
            }
        };
        let slot = |(leg, _): (&str, &str), attempts: Vec<Vec<Attempt>>| {
            let path = format!("{}.json", slot_key("any dispatch", &json!(leg), false));
            let saved = Saved { attempts };
            let path = state.path().join("review-parts").join(path);
            assert!(saved.save(&path).is_ok());
        };
        let muse_attempts = vec![seat(1, 0, muse, answer)];
        assert_eq!(
            !readable(state.path(), &muse_attempts, &excluded).is_empty(),
            muse_read
        );
        slot(muse, vec![muse_attempts, vec![]]);
        let others = [0, 1].map(|index| vec![seat(2 + index, index, deepseek, "VERDICT: PASS")]);
        slot(deepseek, others.to_vec());
        let mut seats = Vec::new();
        assert!(list_saved(state.path(), &head, &mut seats, &excluded).is_ok());
        assert_eq!(seats.len(), 2 + usize::from(muse_read));
        let join = evaluate_review_join(&manifest, &head, &excluded, &seats, &[], &Value::Null, 1)
            .unwrap();
        assert_eq!(join.verdict, Some(verdict), "{answer} {excluded:?}");
    }
}
