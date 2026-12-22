use super::*;

/// A failed fresh comparison starts the clock even when the last comparison found no lag.
#[test]
fn fetch_and_git_failures_start_clock_when_caught_up() {
    for failure in ["fetch", "rev-parse", "HEAD"] {
        for recover in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let cfg = config(temp.path());
            fs::write(&cfg.token_file, "GH_TOKEN=fixture").unwrap();
            let mut fake = Fake::new(BTreeMap::new());
            fake.tip = fake.head;
            follow(&cfg, &fake, 10.).unwrap();
            assert_eq!(State::load(&cfg.state).behind_since, None);
            fake.git_failure = (failure != "HEAD").then_some(failure);
            fake.broken_head = failure == "HEAD";
            let reason = if failure == "fetch" {
                "fetch_failed"
            } else {
                "git_failed"
            };
            assert_eq!(follow(&cfg, &fake, 20.).unwrap()["reason"], reason);
            assert_eq!(State::load(&cfg.state).behind_since, Some(20.), "{failure}");
            follow(&cfg, &fake, 86_420.).unwrap();
            assert_eq!(*fake.incident_tries.borrow(), 0, "{failure}");
            if recover {
                fake.git_failure = None;
                fake.broken_head = false;
            }
            follow(&cfg, &fake, 86_421.).unwrap();
            assert_eq!(
                *fake.incident_tries.borrow(),
                usize::from(!recover),
                "{failure}"
            );
            assert_eq!(
                State::load(&cfg.state).behind_since,
                (!recover).then_some(20.)
            );
        }
    }
}

/// No progress keeps the same 24-hour window across all early follow responses.
#[test]
fn failed_follow_reasons_share_the_lag_clock() {
    for reason in [
        "fetch_failed",
        "git_failed",
        "not_fast_forward",
        "no_token",
        "not_green",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let cfg = config(temp.path());
        fs::write(&cfg.token_file, "GH_TOKEN=fixture").unwrap();
        let mut fake = Fake::new(BTreeMap::new());
        assert_eq!(follow(&cfg, &fake, 10.).unwrap()["reason"], "not_green");
        match reason {
            "fetch_failed" => fake.git_failure = Some("fetch"),
            "git_failed" => fake.broken_head = true,
            "not_fast_forward" => fake.git_failure = Some("merge-base"),
            "no_token" => fs::remove_file(&cfg.token_file).unwrap(),
            _ => (),
        }
        assert_eq!(follow(&cfg, &fake, 86_410.).unwrap()["reason"], reason);
        assert_eq!(*fake.incident_tries.borrow(), 0, "{reason}");
        assert_eq!(follow(&cfg, &fake, 86_411.).unwrap()["reason"], reason);
        assert_eq!(*fake.incident_tries.borrow(), 1, "{reason}");
        assert_eq!(State::load(&cfg.state).behind_since, Some(10.), "{reason}");
        fake.broken_head = false;
        fake.head = PARENT;
        follow(&cfg, &fake, 86_412.).unwrap();
        assert_eq!(
            State::load(&cfg.state).behind_since,
            Some(86_412.),
            "{reason}"
        );
    }
}

/// Missing or invalid state fields do not grant an export or age the stale-page alert.
#[test]
fn invalid_ledger_restarts_the_grace_window() {
    let temp = tempfile::tempdir().unwrap();
    let cfg = config(temp.path());
    let fake = Fake::new(BTreeMap::new());
    fs::create_dir_all(cfg.state.parent().unwrap()).unwrap();
    for invalid in [
        "not JSON",
        r#"{"green_sha":3,"green_since":"100","alerted":[]}"#,
    ] {
        fs::write(&cfg.state, invalid).unwrap();
        assert_eq!(
            check(&cfg, &fake, 200.).unwrap()["status"],
            "no_green_known"
        );
        assert!(export::tree(&cfg, &fake).is_err());
    }
    fs::write(
        &cfg.state,
        format!(r#"{{"green_sha":"{CURRENT}","green_since":"100"}}"#),
    )
    .unwrap();
    assert_eq!(check(&cfg, &fake, 100_000.).unwrap()["status"], "stale");
    assert_eq!(State::load(&cfg.state).green_since, Some(100_000.));
    let mut state = State::load(&cfg.state);
    state.record(CURRENT, 100_001.);
    assert_eq!(state.green_since, Some(100_000.));
    state.alerted = Some(CURRENT.into());
    state.record(PARENT, 100_002.);
    assert_eq!(state.green_since, Some(100_002.));
    assert_eq!(state.alerted, None);
}

/// The state defaults resolve outside the page, with XDG preferred over the home fallback.
#[test]
fn configuration_defaults_and_refuses_missing_or_invalid_names() {
    let temp = tempfile::tempdir().unwrap();
    let mut env = environment(temp.path());
    env.remove("PLANGRAPH_STATE");
    assert!(Config::read(&env)
        .err()
        .unwrap()
        .contains("PLANGRAPH_STATE"));
    let home = temp.path().join("home");
    env.insert("HOME".into(), home.display().to_string());
    let cfg = Config::read(&env).unwrap();
    assert_eq!(
        cfg.state,
        home.join(".local/state/plangraph/live-follow.json")
    );
    assert_eq!(cfg.workflow, ".github/workflows/tests.yml");
    assert_eq!(cfg.grace, 1800.);
    env.insert(
        "XDG_STATE_HOME".into(),
        home.join("xdg").display().to_string(),
    );
    env.insert(
        "PLANGRAPH_CI_WORKFLOW_PATH".into(),
        ".github/workflows/other.yml".into(),
    );
    let cfg = Config::read(&env).unwrap();
    assert_eq!(cfg.state, home.join("xdg/plangraph/live-follow.json"));
    assert_eq!(cfg.workflow, ".github/workflows/other.yml");
    for key in config::REQUIRED {
        let mut missing = env.clone();
        missing.remove(key);
        assert!(Config::read(&missing).err().unwrap().contains(key));
    }
    for (key, value) in [
        ("PLANGRAPH_ALERT_GRACE_S", "0"),
        ("PLANGRAPH_ALERT_CMD", "'"),
    ] {
        let mut bad = env.clone();
        bad.insert(key.into(), value.into());
        assert!(Config::read(&bad).err().unwrap().contains(key));
    }
}

/// Reject the direct and resolved spellings of served state and overlapping exports.
#[cfg(unix)]
#[test]
fn state_and_export_overlap_refusals() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir(path.join("out")).unwrap();
    fs::create_dir(path.join("private")).unwrap();
    fs::write(path.join("private/real"), "").unwrap();
    symlink(path.join("out"), path.join("alias")).unwrap();
    symlink(path.join("private/real"), path.join("out/points-out")).unwrap();
    for location in [
        "out/state.json",
        "out/unused/../state.json",
        "alias/state.json",
        "out/points-out",
    ] {
        let mut env = environment(path);
        env.insert(
            "PLANGRAPH_STATE".into(),
            path.join(location).display().to_string(),
        );
        let error = Config::read(&env).err().unwrap();
        assert!(
            error.contains("PLANGRAPH_STATE must be outside PLANGRAPH_OUT"),
            "{location}: {error}"
        );
    }
    for location in [
        "private",
        "private/render-tree",
        "private/render-tree/child",
    ] {
        let mut env = environment(path);
        env.insert(
            "PLANGRAPH_OUT".into(),
            path.join(location).display().to_string(),
        );
        let error = Config::read(&env).err().unwrap();
        let refusal = if location == "private" {
            "PLANGRAPH_STATE must be outside PLANGRAPH_OUT"
        } else {
            "must not overlap render-tree"
        };
        assert!(error.contains(refusal), "{location}: {error}");
    }
    fs::create_dir(path.join("out/archive")).unwrap();
    symlink(path.join("out/archive"), path.join("private/render-tree")).unwrap();
    assert!(Config::read(&environment(path))
        .err()
        .unwrap()
        .contains("must not overlap render-tree"));
    fs::remove_file(path.join("private/render-tree")).unwrap();
    let fake = Fake::new(BTreeMap::new());
    let mut cfg = config(path);
    fs::create_dir(cfg.export()).unwrap();
    fs::write(cfg.export().join("keep"), "existing").unwrap();
    fs::write(&cfg.state, format!(r#"{{"green_sha":"{CURRENT}"}}"#)).unwrap();
    for served in [false, true] {
        if served {
            cfg.out = cfg.export();
        } else {
            cfg.tree = cfg.export();
        }
        assert_eq!(export::tree(&cfg, &fake), Err(Some(CURRENT.into())));
        assert_eq!(
            fs::read_to_string(cfg.export().join("keep")).unwrap(),
            "existing"
        );
    }
}

/// Run the actual unit's script with a failed export and a previously served page.
#[test]
fn service_export_failure_preserves_the_page() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-render.service");
    let script = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart=:/bin/bash -o pipefail -c '"))
        .unwrap()
        .rsplit_once("' render ")
        .unwrap()
        .0;
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("served with spaces");
    fs::create_dir(&out).unwrap();
    let page = out.join("plan-cdn.html");
    fs::write(&page, "previous page").unwrap();
    let result = pg_worker_core::host_command::capture(
        Command::new("bash")
            .args(["-o", "pipefail", "-c", script, "render", "/bin/false"])
            .env("PLANGRAPH_OUT", &out)
            .env("T", &page),
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(page).unwrap(), "previous page");
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
}

/// GitHub credentials travel only in the request environment, and command failures return no text.
#[test]
fn credentialed_commands_keep_arguments_and_failures_private() {
    let fixture = "fixture credential";
    let command = runs_command("owner/repo", TIP, fixture);
    assert_eq!(
        command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "api",
            &format!("repos/owner/repo/actions/runs?head_sha={TIP}&per_page=100")
        ]
    );
    assert_eq!(
        command
            .get_envs()
            .find(|(key, _)| *key == "GH_TOKEN")
            .unwrap()
            .1
            .unwrap(),
        fixture
    );
    assert!(output(
        Command::new("sh")
            .args(["-c", "printf '%s' \"$GH_TOKEN\"; exit 1"])
            .env("GH_TOKEN", fixture)
    )
    .is_none());
}

/// A stuck command is killed and a descendant holding its output cannot stall collection.
#[test]
fn commands_stop_at_their_deadline_and_reap() {
    let start = std::time::Instant::now();
    assert!(bounded_output(Command::new("sleep").arg("10"), Duration::from_millis(50)).is_none());
    assert!(start.elapsed() < Duration::from_secs(2));
    let text = bounded_output(
        Command::new("sh").args(["-c", "sleep 10 & printf done"]),
        Duration::from_millis(500),
    );
    assert_eq!(text.as_deref(), Some("done"));
}

/// Missing configuration and Keeper refusal return safe diagnostic reasons.
#[test]
fn keeper_refusal_names_reason_without_echoing_response() {
    use std::io::{BufRead, BufReader, Read, Write};
    let temp = tempfile::tempdir().unwrap();
    let token = temp.path().join("token");
    fs::write(&token, "fixture credential").unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let mut env = BTreeMap::from([(
        "PG_URL".into(),
        format!("http://{}", server.local_addr().unwrap()),
    )]);
    assert_eq!(
        deliver_incident(&env, STUCK_ITEM, "test"),
        Err("PG_TOKEN_FILE required".into())
    );
    env.insert("PG_TOKEN_FILE".into(), token.display().to_string());
    env.insert("PLANGRAPH_ALARM_ITEM".into(), "sample:ALARM".into());
    assert!(include_str!("../../../../docs/keeper-operations.md")
        .lines()
        .any(|line| line.contains("plangraph live-page follow") && line.contains(STUCK_ITEM)));
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            for (method, status, body) in [
                ("GET", "200 OK", r#"{"state":"open","incidents":[]}"#),
                ("POST", "403 Forbidden", r#"{"msg":"fixture credential","error":"refused"}"#),
            ] {
                let mut stream = loop {
                    match server.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                        Err(error) => panic!("keeper request: {error}"),
                    }
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut input = BufReader::new(&mut stream);
                let mut line = String::new();
                input.read_line(&mut line).unwrap();
                assert!(line.starts_with(method));
                let mut length = 0;
                loop {
                    line.clear();
                    input.read_line(&mut line).unwrap();
                    if line == "\r\n" { break; }
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                if method == "POST" {
                    let mut body = vec![0; length];
                    input.read_exact(&mut body).unwrap();
                    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["key"], "sample:ALARM");
                }
                write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let cfg = config(temp.path());
        assert!(!Process {
            cfg: &cfg,
            env: &env
        }
        .incident("test"));
        assert_eq!(STUCK_ITEM, "plangraph:PH-UI-STABLE");
    });
}

/// The service always reads render.env, and the default drop-in neither overrides it nor clears it.
#[test]
fn render_service_reads_env_before_using_its_paths() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-render.service");
    let drop_in = include_str!(
        "../../../../deploy/systemd/plangraph-render.service.d/live-tree.conf.example"
    );
    let example = include_str!("../../../../deploy/systemd/render.env.example");
    assert!(unit
        .lines()
        .any(|line| line == "EnvironmentFile=%h/.config/plangraph/render.env"));
    assert!(!drop_in
        .lines()
        .any(|line| line.starts_with("EnvironmentFile=")));
    let out = example
        .lines()
        .find_map(|line| line.strip_prefix("PLANGRAPH_OUT="))
        .unwrap();
    let state = example
        .lines()
        .find_map(|line| line.strip_prefix("PLANGRAPH_STATE="))
        .unwrap();
    assert!(!Path::new(state).starts_with(out));
}
