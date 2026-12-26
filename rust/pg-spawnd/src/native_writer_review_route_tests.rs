use super::*;
use std::fs;

/// The review planner receives the pair requirement from the saved writer card.
#[test]
fn native_review_preserves_the_launch_cards_seat_policy() {
    let dir = tempfile::tempdir().unwrap();
    const FIXTURE: &str = "PG_NATIVE_REVIEW_ROUTE_FIXTURE";
    if std::env::var_os(FIXTURE).is_none() {
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, "1")
            .env("XDG_CONFIG_HOME", dir.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let (mut host, _, _) = super::super::sandbox_tests::fixture_host(&dir);
    host.git(&["update-ref", &host.base_pin(), "HEAD"]).unwrap();
    let output = pg_worker_core::git_test_support::command(&host.cwd)
        .args([
            "commit",
            "--allow-empty",
            "-qm",
            "fixture\n\nWriter: gpt-6.2-sol",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let head = host.git(&["rev-parse", "HEAD"]).unwrap();
    host.python_src = Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    host.review_cli = vec![
        "sh".into(),
        "-c".into(),
        r#"printf '{"legs":[],"skipped":[%s]}\n' "$5""#.into(),
        "fixture-route".into(),
    ];
    let request = host.record_path.with_file_name("native-request.json");
    fs::create_dir_all(request.parent().unwrap()).unwrap();
    for (card, required) in [
        (json!({}), false),
        (json!({"required_review_pair":true}), true),
        (json!({"risk_tags":["auth"]}), false),
        (
            json!({"paths":["src/auth/token.rs"],"write_set":["src/auth"]}),
            false,
        ),
    ] {
        fs::write(&request, json!({"card":card}).to_string()).unwrap();
        let (_, digest) = crate::native_writer_scope::read_request(&request).unwrap();
        fs::write(
            &host.record_path,
            json!({"native_request_sha256":digest}).to_string(),
        )
        .unwrap();
        let result = host.review_run(&head, None).unwrap();
        let routed = &result["causes"][0];
        assert_eq!(routed["required_review_pair"], required, "{routed}");
        assert_eq!(routed["risk_tags"], card["risk_tags"], "{routed}");
        assert_eq!(routed["paths"], card["paths"], "{routed}");
        assert_eq!(routed["write_set"], card["write_set"], "{routed}");
        assert_eq!(routed["native_request_sha256"], digest);
    }
    fs::write(&host.record_path, "{}").unwrap();
    assert_eq!(
        host.review_run(&head, None).unwrap_err(),
        "native request has no verified launch digest"
    );
    let (_, digest) = crate::native_writer_scope::read_request(&request).unwrap();
    fs::write(
        &host.record_path,
        json!({"native_request_sha256":digest}).to_string(),
    )
    .unwrap();
    fs::write(&request, "{}").unwrap();
    assert!(host
        .review_run(&head, None)
        .unwrap_err()
        .starts_with("native-request.json changed"));
}

/// An explicit single-seat pin cannot satisfy a required pair.
#[test]
fn native_review_refuses_a_single_leg_pin_on_a_pair_card() {
    let mut card = json!({"review_leg":"fixture", "review_override_reason":"fixture review"});
    assert!(review_override(&card).unwrap().is_some());
    card["risk_tags"] = json!(["auth"]);
    assert_eq!(
        review_override(&card).unwrap_err(),
        "review_leg_conflicts_with_required_review_pair"
    );
    card["risk_tags"] = json!(["secrets"]);
    assert_eq!(
        review_override(&card).unwrap_err(),
        "review_leg_conflicts_with_required_review_pair"
    );
    card["required_review_pair"] = json!(true);
    assert_eq!(
        review_override(&card).unwrap_err(),
        "review_leg_conflicts_with_required_review_pair"
    );
}

/// A host-local seat shortage leaves fleet admission available for the same review card.
#[test]
fn native_review_preflight_leaves_placement_open_after_local_pair_shortage() {
    let dir = tempfile::tempdir().unwrap();
    let (host, repo, _) = super::super::sandbox_tests::fixture_host(&dir);
    let card = json!({"repository_review_required":true,"review_workspace":true,
                      "required_review_pair":true});
    let preview = |message: &str, pinned: bool| {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "printf '%s\\n' \"$1\" >&2; exit 2",
            "fixture",
            message,
        ]);
        if pinned {
            command.env("PLANGRAPH_PLACED_HOST", "fixture");
        } else {
            command.env_remove("PLANGRAPH_PLACED_HOST");
        }
        host.review_preflight(&mut command, &repo, &card, &[], "fixture-head")
    };
    let shortage = "two distinct review families unavailable: seated none; missing google";
    assert!(matches!(
        preview(shortage, false).unwrap(),
        ReviewPreview::Placement(_)
    ));
    assert!(
        matches!(preview(shortage, true).unwrap(), ReviewPreview::Deferred(result)
        if result["reason"] == shortage)
    );
    let refusal = "base_stale: cannot prove the reviewed commits";
    assert!(preview(refusal, false).unwrap_err().contains(refusal));
}

/// A host pair forbids a pin and an order cannot substitute for the credential chain.
#[test]
fn native_review_credential_order_stays_inside_the_admitted_pair() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reliability.json");
    fs::write(
        &path,
        r#"{"native_writer_review":{"count":2,"order":["google","anthropic"]}}"#,
    )
    .unwrap();
    let readers = ReaderSettings::read(&path).unwrap();
    assert_eq!(
        readers.check_pin().unwrap_err(),
        "review_leg_conflicts_with_required_review_pair"
    );
    let leg = |id, family| json!({"id":id,"family":family,"tool_mode":"tools"});
    let plan = json!({"legs":[leg("fixture-gpt","openai"),leg("fixture-claude","anthropic"),
        leg("fixture-google","google")],
        "review_seats":[leg("fixture-gpt","openai"),leg("fixture-claude","anthropic")]});
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = || pg_worker_core::writer_families::python_command(Some(&root));
    let pins = crate::cli_review::comparison_seat(&plan, &[], None, true, readers.order(), &python)
        .unwrap();
    assert_eq!(
        pins,
        [
            ("fixture-claude", "anthropic".into()),
            ("fixture-gpt", "openai".into()),
        ]
    );
    let pins = crate::cli_review::comparison_seat(
        &plan,
        &[],
        Some("google"),
        true,
        readers.order(),
        &python,
    )
    .unwrap();
    assert!(pins.is_empty(), "{pins:?}");
}
