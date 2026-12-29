//! `plangraph keeper --as ROLE`: profile resolution, refusals and the client's environment.
use plangraph_cli::site::config::SiteConfig;
use plangraph_cli::site::keeper_as::{absolute_file_args, plan};
use std::fs;
use std::path::Path;

/// Send router evidence through the real CLI with a fixture transport.
#[cfg(unix)]
fn router_evidence_command(role: &str) -> (std::process::Output, Option<String>) {
    let (dir, _) = world(true);
    let p = dir.path();
    let curl_args = p.join("curl-args");
    let fake = p.join("fake-python");
    pg_worker_core::executable_test_support::write_executable(&fake, "#!/bin/sh\nexit 7\n");
    pg_worker_core::executable_test_support::write_executable(
        p.join("curl"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$KEEPER_FIXTURE_ARGS\"\nprintf '%s\\n200\\napplication/json\\n17' '{\"verified\":true}'\n",
    );
    fs::write(
        p.join("site.toml"),
        format!(
            "[paths]\ncheckout = \"{}\"\n[keeper]\nurl = \"http://keeper.invalid:1\"\npython = \"{}\"\n[keeper.profiles.router]\ntoken_file = \"~/po.token\"\n[keeper.profiles.l1]\ntoken_file = \"~/po.token\"\n",
            p.join("checkout").display(),
            fake.display(),
        ),
    ).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "keeper",
            "--as",
            role,
            "evidence",
            "--router",
            "demo:ITEM",
            "--kind",
            "commit",
            "--commit",
            &"a".repeat(40),
        ])
        .env("HOME", p)
        .env("XDG_STATE_HOME", p.join("state"))
        .env("PLANGRAPH_SITE_CONFIG", p.join("site.toml"))
        .env("KEEPER_FIXTURE_ARGS", &curl_args)
        .env("PATH", p)
        .output()
        .unwrap();
    (out, fs::read_to_string(curl_args).ok())
}

/// The router profile sends the existing route without a claimant epoch.
#[cfg(unix)]
#[test]
fn router_evidence_sends_existing_route_and_reference() {
    let (out, args) = router_evidence_command("router");
    assert!(out.status.success(), "{out:?}");
    let args = args.unwrap();
    assert!(args
        .lines()
        .any(|arg| arg.ends_with("/v1/add_evidence_router")));
    let body: serde_json::Value = serde_json::from_str(args.lines().last().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"key":"demo:ITEM","kind":"commit","ref":{"commit":"a".repeat(40)}})
    );
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply, serde_json::json!({"verified":true}));
}

/// A different profile cannot send a router evidence request.
#[cfg(unix)]
#[test]
fn router_evidence_refuses_non_router_profile() {
    let (out, args) = router_evidence_command("l1");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("router_profile_required"),
        "{out:?}"
    );
    assert!(args.is_none());
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn relative_file_arguments_resolve_from_the_callers_directory() {
    let cwd = Path::new("/job/tmp");
    let out = absolute_file_args(
        &strings(&[
            "define",
            "--file",
            "rel.json",
            "--file=sub/x.json",
            "--file",
            "/abs.json",
            "--file",
            "-",
            "plain.json",
        ]),
        cwd,
    );
    assert_eq!(
        out,
        [
            "define",
            "--file",
            "/job/tmp/rel.json",
            "--file=/job/tmp/sub/x.json",
            "--file",
            "/abs.json",
            "--file",
            "-",
            "plain.json"
        ]
    );
}

fn world(private_token: bool) -> (tempfile::TempDir, SiteConfig) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir_all(p.join("checkout/src/plangraph/keeper")).unwrap();
    fs::write(p.join("checkout/src/plangraph/keeper/cli.py"), "").unwrap();
    fs::write(p.join("po.token"), "x\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if private_token {
            fs::Permissions::from_mode(0o600)
        } else {
            fs::Permissions::from_mode(0o644)
        };
        fs::set_permissions(p.join("po.token"), mode).unwrap();
    }
    #[cfg(not(unix))]
    let _ = private_token;
    let cfg = SiteConfig::parse(&format!(
        "[paths]\ncheckout = \"{}\"\n[keeper]\nurl = \"http://keeper.invalid:1\"\ntimeout_s = 60\n[keeper.profiles.plan-order]\ntoken_file = \"~/po.token\"\ntimeout_s = 120\n[keeper.profiles.other]\ntoken_file = \"~/po.token\"\nurl = \"http://other.invalid:2\"\n",
        p.join("checkout").display()
    ))
    .unwrap();
    (dir, cfg)
}

#[test]
fn a_profile_sets_url_token_file_pythonpath_and_timeout() {
    let (dir, cfg) = world(true);
    let home = dir.path();
    let inv = plan(
        home,
        &cfg,
        "plan-order",
        &strings(&["show", "K"]),
        Path::new("/x"),
    )
    .unwrap();
    if cfg!(unix) {
        assert_eq!(
            inv.program,
            std::env::current_exe().unwrap().to_string_lossy()
        );
        assert_eq!(
            inv.args,
            [
                "keeper-policy",
                "client",
                "--python",
                "python3",
                "--",
                "show",
                "K"
            ]
        );
    } else {
        assert_eq!(inv.program, "python3");
        assert_eq!(inv.args, ["-m", "plangraph.keeper.cli", "show", "K"]);
    }
    assert_eq!(inv.cwd, home.join("checkout"));
    assert_eq!(inv.timeout.as_secs(), 120);
    let env: std::collections::BTreeMap<_, _> = inv.env.iter().cloned().collect();
    assert_eq!(env["PG_URL"], "http://keeper.invalid:1");
    assert_eq!(
        env["PG_TOKEN_FILE"],
        home.join("po.token").to_string_lossy()
    );
    assert_eq!(
        env["PYTHONPATH"],
        home.join("checkout/src").to_string_lossy()
    );
    let other = plan(home, &cfg, "other", &[], Path::new("/x")).unwrap();
    assert_eq!(other.timeout.as_secs(), 60);
    assert!(other
        .env
        .contains(&("PG_URL".into(), "http://other.invalid:2".into())));
}

/// The profile reaches both native text adapters even without the compatibility script.
#[cfg(unix)]
#[test]
fn profile_routes_scope_and_batch_heartbeat_to_native_text_adapters() {
    let (dir, cfg) = world(true);
    let home = dir.path();
    fs::remove_file(home.join("checkout/src/plangraph/keeper/cli.py")).unwrap();
    for args in [
        vec!["whoami"],
        vec!["heartbeat-batch", "--claim", "demo:ITEM", "4"],
    ] {
        let invocation = plan(home, &cfg, "plan-order", &strings(&args), home).unwrap();
        assert_eq!(
            invocation.program,
            std::env::current_exe().unwrap().to_string_lossy()
        );
        assert_eq!(
            &invocation.args[..5],
            ["keeper-policy", "client", "--python", "python3", "--"]
        );
        assert_eq!(invocation.args[5..], args);
    }
}

/// The role-scoped planner selects the native lease client when a run ID is present.
#[cfg(unix)]
#[test]
fn profile_routes_explicit_run_bound_lease_verbs_to_native_client() {
    const CHILD: &str = "PG_TEST_RUN_BOUND_PROFILE";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "profile_routes_explicit_run_bound_lease_verbs_to_native_client",
            ])
            .env(CHILD, "1")
            .env("PG_CLAIM_RUN_ID", "run-fixture")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }

    let (dir, cfg) = world(true);
    let home = dir.path();
    for verb in ["claim", "claim-batch", "heartbeat", "release"] {
        let options = strings(&["--json", verb]);
        let invocation = plan(home, &cfg, "plan-order", &options, home).unwrap();
        assert!(
            invocation.args.starts_with(&strings(&[
                "keeper-policy",
                "client",
                "--python",
                "python3",
                "--"
            ])),
            "{verb}: {invocation:?}"
        );
        assert_eq!(invocation.args[5..], options, "{verb}");
    }
}

/// Reads retain compatibility and lease writes require the native redirect policy.
#[cfg(unix)]
#[test]
fn keeper_client_preserves_compatibility_reads_with_a_run_id() {
    let dir = tempfile::tempdir().unwrap();
    let python = dir.path().join("fixture-python");
    pg_worker_core::executable_test_support::write_executable(
        &python,
        "#!/bin/sh\n[ \"$2\" = plangraph.keeper.cli ] || exit 3\nprintf '%s\\n' \"$@\"\n",
    );
    for (verb, run, falls_back) in [
        ("show", Some("run-fixture"), true),
        ("heartbeat-batch", None, false),
        ("heartbeat-batch", Some("run-fixture"), false),
    ] {
        let mut client = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"));
        client.args(["keeper-policy", "client", "--python"]);
        client.arg(&python).args(["--", "--json", verb]);
        client.env_remove("PG_CLAIM_RUN_ID");
        if let Some(run) = run {
            client.env("PG_CLAIM_RUN_ID", run);
        }
        let output = client.output().unwrap();
        if falls_back {
            assert!(output.status.success(), "{verb}: {output:?}");
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                format!("-m\nplangraph.keeper.cli\n--json\n{verb}\n")
            );
        } else {
            assert!(!output.status.success(), "{verb}: {output:?}");
            assert!(output.stdout.is_empty(), "{verb}: {output:?}");
        }
    }
}

/// A legacy release keeps working with a mismatched Python and refuses a cross-origin redirect.
#[cfg(unix)]
#[test]
fn legacy_lease_client_uses_rust_transport_when_python_differs() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        process::Command,
    };
    let dir = tempfile::tempdir().unwrap();
    let python = dir.path().join("fixture-python");
    let token = dir.path().join("fixture-token");
    fs::write(&token, "fixture-credential").unwrap();
    pg_worker_core::executable_test_support::write_executable(
        &python,
        "#!/bin/sh\nprintf '%s\\n' 'py_version_short = 0.0'\n",
    );
    for status in [200, 307] {
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", origin.local_addr().unwrap());
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let location = target.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = origin.accept().unwrap();
            let mut request = BufReader::new(&mut stream);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert!(line.starts_with("POST /v1/release?fmt=json "));
            let mut length = 0;
            loop {
                line.clear();
                assert_ne!(request.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            request.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"key":"demo:ITEM","epoch":7})
            );
            let body = r#"{"key":"demo:ITEM"}"#;
            write!(stream, "HTTP/1.1 {status} Fixture\r\nLocation: http://{location}/elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper-policy", "client", "--python"])
            .arg(&python)
            .args(["--", "release", "--json", "demo:ITEM"])
            .env_remove("PG_CLAIM_RUN_ID")
            .env("PG_URL", url)
            .env("PG_TOKEN_FILE", &token)
            .env("PG_EPOCH", "7")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), status == 200, "{output:?}");
        if status == 307 {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("HTTP 307"),
                "{output:?}"
            );
        }
        server.join().unwrap();
        assert!(
            matches!(target.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
}

/// Role-scoped previews resolve caller-relative files and run the native client with profile credentials.
#[test]
fn role_scoped_preview_routes_abbreviations_and_global_options() {
    let (dir, cfg) = world(true);
    assert!(dir
        .path()
        .join("checkout/src/plangraph/keeper/cli.py")
        .is_file());
    let cwd = dir.path().join("caller");
    let args = strings(&[
        "--conf=fixture",
        "--js",
        "define",
        "--ch",
        "--file=items.json",
    ]);
    let invocation = plan(dir.path(), &cfg, "plan-order", &args, &cwd).unwrap();
    assert_eq!(
        invocation.program,
        std::env::current_exe().unwrap().to_string_lossy()
    );
    assert_eq!(invocation.cwd, cwd);
    assert_eq!(
        invocation.args,
        [
            "keeper".into(),
            "define".into(),
            "--check".into(),
            format!("--file={}", cwd.join("items.json").display()),
            "--json".into()
        ]
    );
    assert!(invocation
        .env
        .contains(&("PG_URL".into(), "http://keeper.invalid:1".into())));
    assert_eq!(invocation.timeout.as_secs(), 120);
}

#[test]
fn refusals_name_the_missing_key_never_a_value() {
    let (dir, cfg) = world(true);
    let err = plan(dir.path(), &cfg, "nobody", &[], Path::new("/x")).unwrap_err();
    assert_eq!(
        err,
        "site config has no keeper.profiles.nobody (needs token_file)"
    );
    let mut no_url = cfg.clone();
    no_url.keeper.url = None;
    assert_eq!(
        plan(dir.path(), &no_url, "plan-order", &[], Path::new("/x")).unwrap_err(),
        "site config has no keeper.url"
    );
    fs::remove_file(dir.path().join("po.token")).unwrap();
    assert!(plan(dir.path(), &cfg, "plan-order", &[], Path::new("/x"))
        .unwrap_err()
        .starts_with("keeper.profiles.plan-order.token_file: token file missing"));
}

#[cfg(unix)]
#[test]
fn a_token_file_other_accounts_can_read_is_refused() {
    let (dir, cfg) = world(false);
    let err = plan(dir.path(), &cfg, "plan-order", &[], Path::new("/x")).unwrap_err();
    assert!(err.contains("readable by other accounts"), "{err}");
}

#[test]
fn an_inline_token_is_not_a_config_key() {
    let err = SiteConfig::parse("[keeper.profiles.r]\ntoken_file = \"/t\"\ntoken = \"abc\"\n")
        .unwrap_err();
    assert!(
        err.starts_with("site config invalid: unknown field `token`"),
        "{err}"
    );
    assert!(!err.contains("abc"));
}

#[cfg(unix)]
#[test]
fn the_cli_runs_the_client_in_the_checkout_and_passes_its_exit_code() {
    let (dir, _) = world(true);
    let p = dir.path();
    let fake = p.join("fake-python");
    pg_worker_core::executable_test_support::write_executable(
        &fake,
        "#!/bin/sh\necho \"cwd=$(pwd) url=$PG_URL args=$*\"\nexit 7\n",
    );
    fs::write(
        p.join("site.toml"),
        format!(
            "[paths]\ncheckout = \"{}\"\n[keeper]\nurl = \"http://keeper.invalid:1\"\npython = \"{}\"\n[keeper.profiles.plan-order]\ntoken_file = \"~/po.token\"\n",
            p.join("checkout").display(),
            fake.display()
        ),
    )
    .unwrap();
    fs::create_dir_all(p.join("caller")).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "keeper",
            "--as",
            "plan-order",
            "define",
            "--file",
            "rel.json",
        ])
        .current_dir(p.join("caller"))
        .env("HOME", p)
        .env("XDG_STATE_HOME", p.join("state"))
        .env("PLANGRAPH_SITE_CONFIG", p.join("site.toml"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let checkout = fs::canonicalize(p.join("checkout")).unwrap();
    assert!(
        stdout.contains(&format!("cwd={}", checkout.display())),
        "{stdout}"
    );
    assert!(stdout.contains("url=http://keeper.invalid:1"), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "args=-m plangraph.keeper.cli define --file {}",
            p.join("caller/rel.json").display()
        )),
        "{stdout}"
    );
    let log = fs::read_to_string(p.join("state/plangraph/site-commands.jsonl")).unwrap();
    assert!(
        log.contains("\"role\":\"plan-order\"") && log.contains("\"exit\":7"),
        "{log}"
    );
}

// A missing pg global-option argument must reach argparse, not the preview router.
#[test]
fn a_missing_config_value_does_not_dispatch_to_the_native_preview() {
    let (dir, cfg) = world(true);
    let options = strings(&[
        "--config",
        "--json",
        "define",
        "--check",
        "--file",
        "fixture.json",
    ]);
    let invocation = plan(
        dir.path(),
        &cfg,
        "plan-order",
        &options,
        Path::new("/caller"),
    )
    .unwrap();
    assert!(invocation
        .args
        .windows(2)
        .any(|pair| pair == ["--config", "--json"]));
    assert_ne!(
        invocation.program,
        std::env::current_exe().unwrap().to_string_lossy()
    );
}
