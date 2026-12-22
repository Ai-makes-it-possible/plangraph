use super::*;
use std::{net::TcpListener, os::unix::fs::PermissionsExt};

const BROKEN: &str = "#!/bin/sh
echo 'bwrap: setting up uid map: Permission denied' >&2
exit 1
";

/// The settings of the service with another program in the place of bwrap.
fn with_bwrap(site: &Fixture, name: &str) -> Web {
    let mut web = site.web();
    web.npm.bwrap = site.path(name);
    web
}

/// A folder outside the build that only its owner's read and search rights open.
fn outside(site: &Fixture) -> PathBuf {
    let path = site.path("outside");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).unwrap();
    path
}

/// The permission bits of a folder.
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn neither_npm_step_reads_the_home_folder_or_the_state_file_or_writes_the_node_folder() {
    if !jail_starts() {
        return;
    }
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
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    site.ui("port", &listener.local_addr().unwrap().port().to_string());
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.record("net"), "ci connected\nrun cut off\n");
}

#[test]
fn without_a_working_bwrap_nothing_is_built_and_the_last_good_build_stays() {
    let site = Fixture::new();
    assert_eq!(site.web().npm.bwrap, Path::new("/usr/bin/bwrap"));
    site.seed();
    pg_worker_core::executable_test_support::write_executable(site.path("broken-bwrap"), BROKEN);
    for (program, reason) in [
        ("no-bwrap", "is not installed"),
        ("broken-bwrap", "setting up uid map"),
    ] {
        // A new alert record: the two programs would else count as one outage.
        let _ = fs::remove_file(site.path("private/web-alerts.json"));
        site.alerts.borrow_mut().clear();
        let web = with_bwrap(&site, program);
        for marker in ["two", "three"] {
            assert_eq!(site.publish_with(&web, marker), 0, "{program}");
            assert_eq!(
                site.served("index.html").unwrap().trim(),
                built_page("main")
            );
            assert_eq!(site.served("plan.json").unwrap(), plan(marker));
        }
        assert_eq!(site.npm_calls(), 0, "{program}: npm never runs outside");
        assert!(!site.path("private/web-builds/failed").exists());
        assert_eq!(site.alerts().len(), 1, "{program}");
        assert!(site.alerts()[0].contains(reason), "{:?}", site.alerts());
        assert!(site.alerts()[0].contains("last good build"));
    }
}

#[test]
fn a_repaired_host_builds_on_the_next_publication() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.seed();
    site.ui("src/main.js", "newer");
    assert_eq!(site.publish_with(&with_bwrap(&site, "no-bwrap"), "one"), 0);
    assert_eq!(site.publish("two"), 0);
    assert_eq!(
        site.served("index.html").unwrap().trim(),
        built_page("newer")
    );
}

#[test]
fn a_bwrap_that_cannot_start_gives_its_reason_when_there_is_no_build() {
    let site = Fixture::new();
    pg_worker_core::executable_test_support::write_executable(site.path("broken-bwrap"), BROKEN);
    assert_eq!(
        site.publish_with(&with_bwrap(&site, "broken-bwrap"), "one"),
        1
    );
    assert_eq!(site.npm_calls(), 0);
    assert!(!site.cfg.out.join("site").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("setting up uid map"), "{alert}");
    assert!(alert.contains("not switched"), "{alert}");
}

/// A stand-in for bwrap that notes the arguments of every start, then does as `script` says.
fn recording_bwrap(site: &Fixture, script: &str) -> Web {
    pg_worker_core::executable_test_support::write_executable(
        site.path("noting-bwrap"),
        format!("#!/bin/sh\necho \"$*\" >> \"$0.calls\"\n{script}"),
    );
    with_bwrap(site, "noting-bwrap")
}

/// The arguments of each start of the stand-in.
fn starts(site: &Fixture) -> Vec<String> {
    let noted = fs::read_to_string(site.path("noting-bwrap.calls")).unwrap();
    noted.lines().map(str::to_owned).collect()
}

/// How many writable folders these arguments bind.
fn writable(start: &str) -> usize {
    start.split(' ').filter(|word| *word == "--bind").count()
}

#[test]
fn a_bwrap_that_breaks_while_npm_runs_is_a_fault_of_the_host() {
    let site = Fixture::new();
    // The first start works, as the probe before the build; every later one fails.
    let web = recording_bwrap(
        &site,
        "test -e \"$0.used\" || { : > \"$0.used\"; exit 0; }\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n",
    );
    assert_eq!(site.publish_with(&web, "one"), 1);
    assert!(!site.path("private/web-builds/failed").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("setting up uid map"), "{alert}");
    let starts = starts(&site);
    let writes: Vec<_> = starts.iter().map(|start| writable(start)).collect();
    assert_eq!(writes, [0, 3, 0, 1], "probe, npm ci, probe, rights");
    for probe in [&starts[0], &starts[2]] {
        assert!(probe.ends_with("--chdir / -- node --version"), "{probe}");
    }
}

/// The repair of rights never walks the folder on the host, where a link could lead anywhere.
#[test]
fn rights_are_given_back_only_inside_the_jail() {
    let site = Fixture::new();
    site.seed();
    site.write("private/web-builds/.tmp-stopped/ui/sealed/file", "");
    let left = fs::canonicalize(site.path("private/web-builds/.tmp-stopped")).unwrap();
    let sealed = left.join("ui/sealed");
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
    let web = recording_bwrap(&site, "exit 1\n");
    assert_eq!(site.publish_with(&web, "one"), 0);
    assert_eq!(site.served("plan.json").unwrap(), plan("one"));
    let kept = mode(&sealed);
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(kept, 0, "without the jail nothing is given back");
    let rights = &starts(&site)[0];
    let folder = left.display();
    assert!(rights.contains("--unshare-net"), "{rights}");
    assert_eq!(writable(rights), 1, "{rights}");
    assert!(
        rights.contains(&format!("--bind {folder} {folder} ")),
        "{rights}"
    );
    assert!(
        rights.ends_with(&format!("-- /bin/chmod -R u+rwX {folder}")),
        "{rights}"
    );
}

#[test]
fn a_build_that_shuts_its_own_folder_is_still_a_failed_build() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.ui("shut", "");
    assert_eq!(site.publish("one"), 1);
    assert!(site.path("private/web-builds/failed").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("npm ci --ignore-scripts failed"), "{alert}");
    assert_eq!(site.scratch_left(), 0);
}

#[test]
fn a_linked_npm_folder_is_refused_as_a_fault_of_the_host() {
    for name in ["npm-cache", "npm-home"] {
        let site = Fixture::new();
        site.write("elsewhere/kept", "");
        fs::create_dir_all(site.path("private")).unwrap();
        symlink(site.path("elsewhere"), site.path("private").join(name)).unwrap();
        assert_eq!(site.publish("one"), 1, "{name}");
        assert!(!site.path("elsewhere/npm-calls").exists(), "{name}");
        assert!(site.path("elsewhere/kept").exists(), "{name}");
        assert!(!site.path("private/web-builds/failed").exists(), "{name}");
        let alert = &site.alerts()[0];
        assert!(alert.contains(name), "{alert}");
        assert!(alert.contains("no folder of the account"), "{alert}");
    }
}

#[test]
fn a_node_outside_the_installation_and_usr_is_refused() {
    let mut site = Fixture::new();
    site.write("stray/node", "#!/bin/sh\n");
    fs::set_permissions(site.path("stray/node"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = ["stray", "node/bin"].map(|name| site.path(name).display().to_string());
    site.env.insert(
        "PATH".into(),
        format!("{}:{}:/usr/bin:/bin", path[0], path[1]),
    );
    assert_eq!(site.publish("one"), 1);
    assert_eq!(site.npm_calls(), 0);
    assert!(!site.path("private/web-builds/failed").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("node on PATH lies outside"), "{alert}");
}

#[test]
fn a_node_that_does_not_start_in_the_jail_is_a_fault_of_the_host() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    // The installation's node comes first on the jail's PATH, before any of the system.
    fs::write(site.path("node/bin/node"), "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(site.publish("one"), 1);
    assert_eq!(site.npm_calls(), 0);
    assert!(!site.path("private/web-builds/failed").exists());
    let alert = &site.alerts()[0];
    assert!(alert.contains("node --version"), "{alert}");
}

#[test]
fn a_leftover_without_its_owners_rights_is_removed() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    let target = outside(&site);
    site.write("private/web-builds/.tmp-stopped/ui/sealed/file", "");
    let sealed = site.path("private/web-builds/.tmp-stopped/ui/sealed");
    symlink(&target, sealed.join("link")).unwrap();
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.served("plan.json").unwrap(), plan("one"));
    assert_eq!(site.scratch_left(), 0);
    assert_eq!(mode(&target), 0o500, "no right is given through a link");
}

#[test]
fn a_build_that_takes_its_rights_away_leaves_no_folder() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    let target = outside(&site);
    site.ui("seal", &target.display().to_string());
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.scratch_left(), 0);
    // The same was done to npm's home, which the next build has to empty.
    site.ui("src/main.js", "newer");
    assert_eq!(site.publish("two"), 0);
    assert_eq!(
        site.served("index.html").unwrap().trim(),
        built_page("newer")
    );
    assert!(site.alerts().is_empty(), "{:?}", site.alerts());
    assert_eq!(mode(&target), 0o500, "no right is given through a link");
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
        account_home: pg_worker_core::user_database::account_home().ok(),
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

#[test]
fn an_installation_holding_the_accounts_real_home_is_refused() {
    let site = Fixture::new();
    let database = pg_worker_core::user_database::account_home().unwrap();
    let mut web = site.web();
    // The user database names it, not the service's HOME.
    assert_eq!(web.npm.account_home.as_ref(), Some(&database));
    assert_ne!(database, site.path("home"));
    for account_home in [Some(site.path("node/home")), None] {
        let _ = fs::remove_file(site.path("private/web-alerts.json"));
        site.alerts.borrow_mut().clear();
        fs::create_dir_all(site.path("node/home")).unwrap();
        web.npm.account_home = account_home;
        assert_eq!(site.publish_with(&web, "one"), 1);
        assert_eq!(site.npm_calls(), 0);
        let alert = &site.alerts()[0];
        assert!(alert.contains("home"), "{alert}");
        assert!(!site.path("private/web-builds/failed").exists());
    }
}

#[test]
fn a_folder_the_jail_cannot_open_is_reported_with_the_jails_reason() {
    let site = Fixture::new();
    site.write("private/npm-home/sealed/file", "");
    let sealed = site.path("private/npm-home/sealed");
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
    pg_worker_core::executable_test_support::write_executable(site.path("broken-bwrap"), BROKEN);
    let web = with_bwrap(&site, "broken-bwrap");
    let code = site.publish_with(&web, "one");
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(code, 1);
    assert!(!site.path("private/web-builds/failed").exists());
    let alert = &site.alerts()[0];
    let both = "the folder cannot be removed (permission denied); \
                giving its rights back failed as well: bwrap: setting up uid map";
    assert!(alert.contains(both), "{alert}");
}
