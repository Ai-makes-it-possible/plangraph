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
                "pg-owner-web pass_dir has no waiting or previously seen role",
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
            fs::write(pass.join("writer.seen"), "").unwrap();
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

/// Setup reads the XDG root selected by the same merged environment as owner serve.
#[test]
fn owner_web_setup_uses_config_from_the_environment_file() {
    let fixture = Fixture::new();
    let config = fixture.root.path().join("other-config");
    fs::create_dir_all(config.join("plangraph")).unwrap();
    let env = fixture.root.path().join("fixture.env");
    fs::write(&env, format!("XDG_CONFIG_HOME={}\n", config.display())).unwrap();
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    fs::write(config.join("plangraph/owner-web.toml"), example).unwrap();
    let output = fixture
        .command(&["check", "--component", "pg-owner-web"], None)
        .env_remove("XDG_CONFIG_HOME")
        .env("PLANGRAPH_ENV_FILE", env)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let rows = String::from_utf8(output.stdout).unwrap();
    assert!(
        rows.contains("overseer_role is unknown in pass_dir"),
        "{rows}"
    );
}
