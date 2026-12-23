use super::*;

#[test]
fn batch_fix_boot_resume_observes_a_stop_requested_during_selection() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let stops = ctx.state.join("stopped-roles");
    fs::create_dir_all(&stops).unwrap();
    let mut host = Fake::new(
        vec![row(OLD, "routing-0001", Some("stopped"), 1)],
        vec![NEW1],
        vec![],
    );
    host.stop_during_resume = Some(stops.join("routing.json"));
    assert_eq!(
        boot_resume(&host, &ctx, "routing", "new-boot"),
        Resume::Skipped("role deliberately stopped".into()),
    );
    assert_eq!(host.launches(), 0);
}

#[test]
fn batch_fix_bad_transcript_does_not_mask_another_roles_stall() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let config = dir.path().join("claude-config");
    let cwd = dir.path().join("work");
    let now = 3_600_000.0;
    let host = Fake::new(
        vec![
            row(OLD, "routing-0001", Some("working"), 1),
            row(NEW1, "other-0001", Some("working"), 1),
        ],
        vec![],
        vec![],
    );
    *host.clock.borrow_mut() = now;
    for (role, id, bytes) in [
        ("routing", OLD, &b"\xff"[..]),
        ("other", NEW1, &br#"{"type":"assistant","timestamp":"1970-01-02T00:00:00Z","message":{"content":[{"type":"tool_use","id":"one","name":"Read","input":{}}]}}"#[..]),
    ] {
        let spec = json!({"model":"m","effort":"e","prompt_file":"fixture.md",
                          "session_id":id,"cwd":cwd,"host":ctx.host});
        fs::write(ctx.state.join("launch").join(format!("{role}.json")), spec.to_string()).unwrap();
        let path = crate::session::round_cli::transcript_path_at(&config, cwd.to_str().unwrap(), id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    super::super::stalled::check(
        &host,
        &ctx,
        &config,
        &["routing".into(), "other".into()],
        |_| true,
    )
    .unwrap();
    assert!(host
        .alerts
        .borrow()
        .iter()
        .any(|line| line.starts_with("STALLED other")));
}
