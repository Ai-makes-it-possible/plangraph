use super::{fs, snapshot, Fixture};

/// The owner write service check reports only notice settings and needs no token.
#[test]
fn owner_web_setup_checks_notice_destination_without_writing() {
    let fixture = Fixture::new();
    let pass = fixture.home.join("fixture-pass");
    fs::create_dir(&pass).unwrap();
    let settings_path = fixture.config.join("owner-web.toml");
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    let settings =
        format!("pass_dir = \"~/fixture-pass\"\noverseer_role = \"fixture-overseer\"\n{example}");
    fs::write(&settings_path, &settings).unwrap();
    for (ready, pass_ready, expected) in [
        (
            false,
            false,
            vec![
                "pg-owner-web pass_dir has no role events file",
                "pg-owner-web overseer_role is unknown in pass_dir",
            ],
        ),
        (
            false,
            true,
            vec!["pg-owner-web overseer_role is unknown in pass_dir"],
        ),
        (true, true, vec!["pg-owner-web notice delivery ready"]),
    ] {
        if pass_ready {
            fs::write(pass.join("writer.events"), "").unwrap();
        }
        if ready {
            fs::write(pass.join("fixture-overseer.seen"), "").unwrap();
        }
        let before = snapshot(&fixture.home);
        let config_before = snapshot(&fixture.config);
        let rows = fixture.run(
            &["check", "--component", "pg-owner-web"],
            None,
            i32::from(!ready),
        );
        assert_eq!(rows.lines().collect::<Vec<_>>(), expected);
        assert_eq!(snapshot(&fixture.home), before);
        assert_eq!(snapshot(&fixture.config), config_before);
    }
    fs::write(
        &settings_path,
        ["fixture-sensitive-field = [\n", &settings].concat(),
    )
    .unwrap();
    let rows = fixture.run(&["check", "--component", "pg-owner-web"], None, 1);
    assert_eq!(
        rows.trim_end(),
        "pg-owner-web owner-web.toml cannot be parsed"
    );
}
