use super::*;
use std::net::TcpListener;

#[test]
fn neither_npm_step_reads_the_home_folder_or_the_state_file_or_writes_the_node_folder() {
    let site = Fixture::new();
    let hidden = ["home/marker", "private/state.json", "token"].map(|name| {
        site.write(name, "private");
        site.path(name).display().to_string()
    });
    site.ui("probe", &format!("{}\n", hidden.join("\n")));
    let real = std::env::var("HOME").unwrap();
    site.ui("real-home", &real);
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.record("looked"), "ci\nrun\n");
    assert_eq!(site.record("seen"), "");
    // Of the account's home only the way to a build folder below it can exist.
    let way = site.root.path().strip_prefix(&real).ok();
    let way = way.and_then(|rest| rest.iter().next()?.to_str());
    for line in site.record("real-home").lines() {
        assert_eq!(line.split_once(' ').map(|parts| parts.1), way, "{line}");
    }
}

#[test]
fn npm_ci_has_the_network_and_npm_run_build_has_none() {
    let site = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    site.ui("port", &listener.local_addr().unwrap().port().to_string());
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.record("net"), "ci connected\nrun cut off\n");
}

#[test]
fn without_a_working_bwrap_nothing_is_built_and_a_repaired_host_builds_at_once() {
    let site = Fixture::new();
    let real = site.web();
    assert_eq!(real.npm.bwrap, Path::new("/usr/bin/bwrap"));
    pg_worker_core::executable_test_support::write_executable(
        site.path("broken-bwrap"),
        "#!/bin/sh\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n",
    );
    assert_eq!(site.publish("one"), 0);
    let calls = site.npm_calls();
    site.ui("src/main.js", "newer");
    for (program, reason) in [
        ("no-bwrap", "is not installed"),
        ("broken-bwrap", "setting up uid map"),
    ] {
        let mut web = site.web();
        web.npm.bwrap = site.path(program);
        site.alerts.borrow_mut().clear();
        for marker in ["two", "three"] {
            assert_eq!(site.publish_with(&web, marker), 0, "{program}");
            assert_eq!(
                site.served("index.html").unwrap().trim(),
                built_page("main")
            );
            assert_eq!(site.served("plan.json").unwrap(), plan(marker));
        }
        assert_eq!(site.npm_calls(), calls, "{program}: npm never runs outside");
        assert!(!site.path("private/web-builds/failed").exists());
        // The second program continues the same outage, so it raises no second alert.
        if program == "no-bwrap" {
            assert_eq!(site.alerts().len(), 1, "{program}");
            assert!(site.alerts()[0].contains(reason), "{:?}", site.alerts());
            assert!(site.alerts()[0].contains("last good build"));
        }
    }
    assert_eq!(site.publish("four"), 0);
    assert_eq!(
        site.served("index.html").unwrap().trim(),
        built_page("newer")
    );
}

#[test]
fn a_bwrap_that_cannot_start_gives_its_reason_when_there_is_no_build() {
    let site = Fixture::new();
    pg_worker_core::executable_test_support::write_executable(
        site.path("broken-bwrap"),
        "#!/bin/sh\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n",
    );
    let mut web = site.web();
    web.npm.bwrap = site.path("broken-bwrap");
    assert_eq!(site.publish_with(&web, "one"), 1);
    assert_eq!(site.npm_calls(), 0);
    assert!(!site.cfg.out.join("site").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("setting up uid map"), "{alert}");
    assert!(alert.contains("not switched"), "{alert}");
}

/// The installation is bound into the jail, so it must hold neither home nor state.
#[test]
fn an_installation_that_would_expose_home_or_state_is_refused() {
    for (prefix, reason) in [
        ("", "holds the home or state folder"),
        ("home", "holds the home or state folder"),
        ("private", "holds the home or state folder"),
    ] {
        let mut site = Fixture::new();
        install_npm(&site.path(prefix), NPM);
        let bin = site.path(prefix).join("bin").display().to_string();
        site.env
            .insert("PATH".into(), format!("{bin}:/usr/bin:/bin"));
        assert_eq!(site.publish("one"), 1, "{prefix}");
        assert_eq!(site.npm_calls(), 0, "{prefix}");
        assert!(site.alerts()[0].contains(reason), "{:?}", site.alerts());
    }
    let mut site = Fixture::new();
    fs::create_dir(site.path("loose")).unwrap();
    pg_worker_core::executable_test_support::write_executable(site.path("loose/npm"), NPM);
    let loose = site.path("loose").display().to_string();
    site.env
        .insert("PATH".into(), format!("{loose}:/usr/bin:/bin"));
    assert_eq!(site.publish("one"), 1);
    assert_eq!(site.npm_calls(), 0);
    assert!(site.alerts()[0].contains("neither a system package"));
}

/// Builds the interface of this checkout with the real npm and an empty cache.
#[test]
#[ignore = "downloads the interface's packages; run by hand to measure a build"]
fn the_real_interface_builds_in_the_jail() {
    let scratch = tempfile::tempdir().unwrap();
    let npm = Npm {
        path: std::env::var_os("PATH").unwrap(),
        sha: "0123456789".into(),
        limit: BUILD_LIMIT,
        bwrap: BWRAP.into(),
        home: std::env::var_os("HOME").unwrap().into(),
    };
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    let start = std::time::Instant::now();
    let (built, fault) =
        web_build::interface(&scratch.path().join("web-builds"), &ui, &npm).unwrap();
    let reason = fault.map(|fault| fault.reason);
    assert_eq!(reason, None);
    eprintln!(
        "built {} files in {:.1} s",
        built.unwrap().len(),
        start.elapsed().as_secs_f64()
    );
}
