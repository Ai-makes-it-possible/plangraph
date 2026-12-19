use super::*;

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
