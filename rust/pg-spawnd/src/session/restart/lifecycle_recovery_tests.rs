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

/// A daemon stop later in the same boot takes the resumed session down again; the pair the
/// stop wrote shows that it was alive then, so the role is resumed once more.
#[test]
fn a_role_that_a_later_daemon_stop_took_down_is_resumed_again_in_the_same_boot() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let host = Fake::new(
        vec![row(OLD, "routing-0001", Some("stopped"), 1)],
        vec![NEW1, NEW2],
        vec![],
    );
    assert_eq!(
        boot_resume(&host, &ctx, "routing", "boot-a"),
        Resume::Started(NEW1.to_owned())
    );
    *host.clock.borrow_mut() += 3600.0;
    pre_shutdown(&host, &ctx, &roles());
    host.rows
        .borrow_mut()
        .iter_mut()
        .for_each(|r| r["state"] = json!("stopped"));
    assert_eq!(
        boot_resume(&host, &ctx, "routing", "boot-a"),
        Resume::Started(NEW2.to_owned())
    );
    // Without a new stop nothing is repeated, and a role stopped on purpose stays stopped.
    host.rows
        .borrow_mut()
        .iter_mut()
        .for_each(|r| r["state"] = json!("stopped"));
    assert!(matches!(
        boot_resume(&host, &ctx, "routing", "boot-a"),
        Resume::Skipped(_)
    ));
    *host.clock.borrow_mut() += 3600.0;
    host.rows
        .borrow_mut()
        .iter_mut()
        .for_each(|r| r["state"] = json!("working"));
    pre_shutdown(&host, &ctx, &roles());
    host.rows
        .borrow_mut()
        .iter_mut()
        .for_each(|r| r["state"] = json!("stopped"));
    fs::create_dir_all(ctx.state.join("stopped-roles")).unwrap();
    fs::write(ctx.state.join("stopped-roles/routing.json"), "{}").unwrap();
    assert_eq!(
        boot_resume(&host, &ctx, "routing", "boot-a"),
        Resume::Skipped("role deliberately stopped".to_owned())
    );
    assert_eq!(host.launches(), 2);
}

/// Two daemon stops within one minute write the same handoff name, and the clock may be set
/// back between a resume and the next stop. The later stop still resumes the role.
#[test]
fn a_second_stop_within_a_minute_or_after_a_clock_set_back_still_resumes() {
    for step in [20.0, -7200.0] {
        let dir = tempfile::tempdir().unwrap();
        setup(dir.path());
        let ctx = ctx(dir.path());
        let host = Fake::new(
            vec![row(OLD, "routing-0001", Some("stopped"), 1)],
            vec![NEW1, NEW2],
            vec![],
        );
        let stop = || {
            host.rows
                .borrow_mut()
                .iter_mut()
                .for_each(|r| r["state"] = json!("stopped"));
        };
        // 99_960 starts a minute. The first stop leaves a pair, the boot resumes from it.
        *host.clock.borrow_mut() = 99_960.0;
        host.rows.borrow_mut()[0]["state"] = json!("working");
        pre_shutdown(&host, &ctx, &roles());
        stop();
        assert_eq!(
            boot_resume(&host, &ctx, "routing", "boot-a"),
            Resume::Started(NEW1.to_owned())
        );
        *host.clock.borrow_mut() = 99_960.0 + step;
        pre_shutdown(&host, &ctx, &roles());
        stop();
        assert_eq!(
            boot_resume(&host, &ctx, "routing", "boot-a"),
            Resume::Started(NEW2.to_owned()),
            "step {step}"
        );
    }
}
