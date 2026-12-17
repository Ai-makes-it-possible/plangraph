use super::*;

const UNIT: &str = "plangraph-render.service";
const RENDER_ENV: &str = ".config/plangraph/render.env";
const LEGACY: &str = ".config/systemd/user/plangraph-render.service.d/legacy.conf";
const SETTINGS: &str = "PLANGRAPH_REPO=example/fixture\nPLANGRAPH_GH_TOKEN_FILE=/fixture/gh.env\n";

/// Prepare an approved render unit update and an installed override from the old renderer.
fn render_candidate() -> Fixture {
    let mut fixture = Fixture::new();
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::write(fixture.repo.join("deploy/systemd").join(UNIT), "new unit\n").unwrap();
    let sources = fixture.repo.join("src/plangraph");
    fs::create_dir_all(&sources).unwrap();
    for name in [
        "__init__",
        "_loaded_identity",
        "views",
        "views_graph",
        "live_follow",
    ] {
        fs::write(
            sources.join(format!("{name}.py")),
            format!("# trusted {name}\n"),
        )
        .unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "."]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "render candidate",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["units"] = json!([UNIT]);
    fs::write(&fixture.config, config.to_string()).unwrap();
    let legacy = fixture.home.join(LEGACY);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(
        &legacy,
        "[Service]\nExecStart=\nExecStart=/fixture/render\n",
    )
    .unwrap();
    fs::write(
        legacy.with_file_name("kg.conf"),
        "[Service]\nEnvironment=PG_KG_GRAPHS=fixture\n",
    )
    .unwrap();
    fs::create_dir_all(fixture.home.join(RENDER_ENV).parent().unwrap()).unwrap();
    let live = fixture.temp.path().join("live");
    let out = fixture.temp.path().join("page");
    fs::create_dir(&live).unwrap();
    fs::create_dir(&out).unwrap();
    fs::write(
        fixture.home.join(RENDER_ENV),
        format!(
            "{SETTINGS}PLANGRAPH_LIVE_TREE={}\nPLANGRAPH_OUT={}\n",
            live.display(),
            out.display()
        ),
    )
    .unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"\n",
    );
    fixture.checks(Some("success"));
    fixture
}

/// Populate the Keeper token path and return the pre-rollout settings.
fn authorize_render(fixture: &Fixture) -> String {
    let settings = fixture.home.join(RENDER_ENV);
    let original = fs::read_to_string(&settings).unwrap();
    let full = format!("{original}PG_TOKEN_FILE=/fixture/keeper-token\n");
    fs::write(settings, &full).unwrap();
    full
}

/// The gated rollout installs trusted gate code and retires the superseded command.
#[test]
fn render_rollout_installs_gate_and_backs_up_old_execstart() {
    let fixture = render_candidate();
    authorize_render(&fixture);
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let unit = fixture.home.join(".config/systemd/user").join(UNIT);
    assert_eq!(fs::read_to_string(unit).unwrap(), "new unit\n");
    let legacy = fixture.home.join(LEGACY);
    assert!(!legacy.exists());
    assert!(fs::read_to_string(legacy.with_extension("conf.backup"))
        .unwrap()
        .contains("/fixture/render"));
    assert!(legacy.with_file_name("kg.conf").exists());
    let config = fs::read_to_string(fixture.home.join(RENDER_ENV)).unwrap();
    let trusted = config
        .lines()
        .find_map(|line| line.strip_prefix("PLANGRAPH_TRUSTED_SRC="))
        .unwrap()
        .trim_matches('"');
    assert_eq!(
        fs::read_to_string(Path::new(trusted).join("plangraph/live_follow.py")).unwrap(),
        "# trusted live_follow\n"
    );
    let calls = fs::read_to_string(fixture.home.join("systemctl.log")).unwrap();
    assert!(calls.contains("--user daemon-reload\n--user restart plangraph-render.service\n"));
}

/// Missing Keeper credentials abort the render installation before replacing its files.
#[test]
fn render_rollout_refuses_config_without_keeper_token() {
    let fixture = render_candidate();
    let output = fixture.run();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("PG_TOKEN_FILE"),
        "{output:?}"
    );
    assert!(fixture.home.join(LEGACY).is_file());
    assert!(!fixture
        .home
        .join(".config/systemd/user")
        .join(UNIT)
        .exists());
}

/// A failing migrated unit leaves the previous command and settings available on the next tick.
#[test]
fn render_rollout_restores_configuration_after_restart_failure() {
    let fixture = render_candidate();
    let settings = authorize_render(&fixture);
    let legacy = fixture.home.join(LEGACY);
    let old_override = fs::read(&legacy).unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\n[ \"$*\" != '--user restart plangraph-render.service' ]\n",
    );
    let output = fixture.run();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("plangraph-render.service restart failed")
    );
    assert_eq!(
        fs::read_to_string(fixture.home.join(RENDER_ENV)).unwrap(),
        settings
    );
    assert_eq!(fs::read(&legacy).unwrap(), old_override);
    assert!(!legacy.with_extension("conf.backup").exists());
    assert!(!fixture
        .home
        .join(".config/systemd/user")
        .join(UNIT)
        .exists());
}
