use super::*;

/// A service instance installs and enables the corresponding instance of its companion.
#[test]
fn release_units_enable_the_companion_timer_instance() {
    let instance = "fixture";
    let service = format!("fixture@{instance}.service");
    let timer = format!("fixture@{instance}.timer");
    let fixture = manifest_unit_fixture(
        &service,
        r#"
[[unit]]
name='fixture'
files=['fixture@.service', 'fixture@.timer']
enable='fixture@.timer'
enable_on_install=true
hosts=['all']
first_run='check'
"#,
        &[
            ("fixture@.service", "[Service]\nExecStart=/bin/true\n"),
            ("fixture@.timer", "[Timer]\nOnBootSec=1min\n"),
        ],
    );
    write_executable(
        fixture.tools.join("systemctl"),
        format!("#!/bin/sh\nif [ \"$2\" = enable ]; then\n  [ \"$4\" = '{timer}' ] || exit 1\n  printf '%s' \"$4\" > \"$HOME/enabled\"\nfi\n"),
    );
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let units = fixture.home.join(".config/systemd/user");
    assert!(units.join(&timer).is_file());
    assert!(!units.join("fixture@.timer").exists());
    assert_eq!(
        fs::read_to_string(fixture.home.join("enabled")).unwrap(),
        timer
    );
}

/// Rollout can publish train units before the operator activates either one.
#[test]
fn release_units_install_train_tick_without_activating_it() {
    let service = "pg-land-train-tick.service";
    let timer = "pg-land-train-tick.timer";
    let mut manifest: toml::Table = include_str!("../../../../deploy/manifest.toml")
        .parse()
        .unwrap();
    manifest.remove("binary");
    manifest
        .get_mut("unit")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .retain(|unit| unit["name"].as_str() == Some("pg-land-train-tick"));
    let manifest = toml::to_string(&manifest).unwrap();
    for selected in [service, timer] {
        let fixture = manifest_unit_fixture(
            selected,
            &manifest,
            &[
                (
                    service,
                    include_str!("../../../../deploy/systemd/pg-land-train-tick.service"),
                ),
                (
                    timer,
                    include_str!("../../../../deploy/systemd/pg-land-train-tick.timer"),
                ),
            ],
        );
        write_executable(
            fixture.tools.join("systemctl"),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"\n",
        );
        let result = fixture.run();
        assert!(result.status.success(), "{selected}: {result:?}");
        let units = fixture.home.join(".config/systemd/user");
        assert!(units.join(selected).is_file());
        assert!(units.join(timer).is_file());
        let calls = fs::read_to_string(fixture.home.join("systemctl.log")).unwrap();
        assert!(!calls.contains("--user enable"), "{selected}: {calls}");
        assert!(!calls.contains("--user restart"), "{selected}: {calls}");
        assert!(!calls.contains("--user start"), "{selected}: {calls}");
    }
}

/// Refuse unsupported placeholders in both otherwise verbatim and rendered units.
#[test]
fn release_units_refuse_unresolved_installer_placeholders() {
    for working_dir in ["", "WorkingDirectory=@ROOT@\n"] {
        let fixture = manifest_unit_fixture(
            "ctx-watchdog.service",
            r#"
[[unit]]
name='ctx-watchdog'
files=['ctx-watchdog.service.in']
hosts=['all']
first_run='check'
"#,
            &[(
                "ctx-watchdog.service.in",
                &format!("[Service]\n{working_dir}ExecStart=@ROUTER_DIR@/bin/ctx-watchdog\n"),
            )],
        );
        let result = fixture.run();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{result:?}");
        assert!(
            stderr.contains("ctx-watchdog.service") && stderr.contains("@ROUTER_DIR@"),
            "{stderr}"
        );
        assert!(!fixture
            .home
            .join(".config/systemd/user/ctx-watchdog.service")
            .exists());
    }
}

/// Publish manifest inputs on the candidate commit and configure the requested rollout unit.
fn manifest_unit_fixture(unit: &str, manifest: &str, sources: &[(&str, &str)]) -> Fixture {
    let mut fixture = Fixture::new();
    review_regressions::amend(&mut fixture, |repo| {
        fs::write(repo.join("deploy/manifest.toml"), manifest).unwrap();
        for (name, text) in sources {
            fs::write(repo.join("deploy/systemd").join(name), text).unwrap();
        }
    });
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["units"] = json!([unit]);
    fs::write(&fixture.config, config.to_string()).unwrap();
    fixture.checks(Some("success"));
    fixture
}

/// Apply the new units before health checks and restart their restored counterparts on failure.
#[test]
fn release_units_restart_during_activation_and_rollback() {
    let mut fixture = first_cycle::known_good_fixture();
    let instance = "fixture";
    let liveness_unit = format!("liveness-watchdog@{instance}.service");
    let units = [
        (
            "plangraph-keeper.service",
            "systemd/plangraph-keeper.service",
        ),
        (
            "plangraph-stall-watchdog.service",
            "relocated/fixture-watchdog.service",
        ),
        (
            liveness_unit.as_str(),
            "liveness/liveness-watchdog@.service",
        ),
        (
            "plangraph-md-sync.service",
            "systemd/plangraph-md-sync.service",
        ),
        (
            "plangraph-render.service",
            "systemd/plangraph-render.service",
        ),
    ];
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::write(
        fixture.repo.join("deploy/manifest.toml"),
        r#"
[[unit]]
name='keeper'
files=['plangraph-keeper.service']
hosts=['all']
first_run='check'
[[unit]]
name='watchdog'
dir='relocated'
files=['fixture-watchdog.service']
hosts=['all']
first_run='check'
[unit.installer]
via='deploy/bootstrap.sh'
step='fixture rendering'
renders=['plangraph-stall-watchdog.service']
enable='plangraph-stall-watchdog.service'
[[unit]]
name='liveness'
dir='liveness'
files=['liveness-watchdog@.service']
hosts=['all']
first_run='check'
[[unit]]
name='md-sync'
files=['plangraph-md-sync.service']
hosts=['all']
first_run='check'
[[unit]]
name='render'
files=['plangraph-render.service']
hosts=['all']
first_run='check'
"#,
    )
    .unwrap();
    for (_, source) in units {
        let source = fixture.repo.join("deploy").join(source);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        let working_dir = if source.ends_with("plangraph-keeper.service") {
            "WorkingDirectory=%h/code/plangraph\n"
        } else if source.ends_with("plangraph-render.service") {
            "ExecStartPre=-/bin/bash -c 'python3 -m plangraph.live_follow follow'\nExecStart=/bin/bash -c 'python3 -m plangraph.live_follow export'\n"
        } else {
            ""
        };
        fs::write(source, format!("new unit\n{working_dir}")).unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "release units",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "../repo", "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["units"] = json!(units.map(|(name, _)| name));
    fs::write(&fixture.config, config.to_string()).unwrap();
    fixture.checks(Some("success"));
    let live = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&live).unwrap();
    for (name, _) in units {
        fs::write(live.join(name), "old installed unit\n").unwrap();
    }
    let drop_in = live.join("plangraph-keeper.service.d/site.conf");
    fs::create_dir_all(drop_in.parent().unwrap()).unwrap();
    let site = "[Service]\nEnvironment=SITE_SETTING=keep\n";
    let kept = "[Service]\nEnvironment=SITE_SETTING=keep\nEnvironment=OTHER=1\nEnvironment=NEXT=2\nEnvironment=OPAQUE=example \\\n  ExecStart=literal\n";
    let legacy = format!("{site}WorkingDirectory=/fixture-old\nExecStart=\nExecStart=/fixture-old \\\n  --flag\nEnvironment=PYTHONPATH=/fixture-old/src OTHER=1\nEnvironment=\"PYTHONPATH=/fixture-old/src\" \\\n  NEXT=2\nEnvironment=OPAQUE=example \\\n  ExecStart=literal\n");
    fs::write(&drop_in, &legacy).unwrap();
    let render_state = fixture
        .home
        .join(".local/state/plangraph/host-sync-render.json");
    fs::create_dir_all(render_state.parent().unwrap()).unwrap();
    fs::write(
        &render_state,
        json!({"green_sha": fixture.base}).to_string(),
    )
    .unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\nif [ \"$2\" = restart ]; then\n shift 3\n for unit; do printf '%s ' \"$unit\"; cat \"$HOME/.config/systemd/user/$unit\"; done >> \"$HOME/restarts\"\n if [ \"$1\" = plangraph-keeper.service ]; then\n cat \"$HOME/.config/systemd/user/plangraph-keeper.service.d/site.conf\" >> \"$HOME/drop-in-reads\"\n cat \"$HOME/.local/state/plangraph/host-sync-render.json\" >> \"$HOME/render-heads\"\n printf '\\n' >> \"$HOME/render-heads\"\n fi\nfi\n",
    );
    fs::write(fixture.home.join("broken"), "").unwrap();

    let result = fixture.run();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(fs::read_to_string(&drop_in).unwrap(), legacy);
    let render_heads: Vec<_> = fs::read_to_string(fixture.home.join("render-heads"))
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["green_sha"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(render_heads, [fixture.tip.clone(), fixture.base.clone()]);
    assert_eq!(
        fs::read_to_string(fixture.home.join("drop-in-reads")).unwrap(),
        format!("{kept}{legacy}")
    );
    assert_eq!(
        fs::read_to_string(fixture.home.join("restarts")).unwrap(),
        ["new unit", "old installed unit"]
            .into_iter()
            .flat_map(|version| units.map(|(name, _)| {
                let mut expected = format!("{name} {version}\n");
                if version == "new unit" && name == "plangraph-keeper.service" {
                    expected.push_str(&format!("WorkingDirectory={}\n", fixture.repo.display()));
                }
                if version == "new unit" && name == "plangraph-render.service" {
                    expected.push_str(&format!("ExecStart=/usr/bin/env \"PLANGRAPH_LIVE_TREE={}\" \"PLANGRAPH_STATE={}\" /bin/bash -c 'python3 -m plangraph.live_follow export'\n", fixture.repo.display(), render_state.display()));
                }
                expected
            }))
            .collect::<String>()
    );
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
}
