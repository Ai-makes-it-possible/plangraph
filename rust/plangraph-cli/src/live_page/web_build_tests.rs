use super::*;
use std::time::Instant;

#[test]
fn a_link_in_the_build_output_is_never_served() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    assert_eq!(site.publish("old"), 0);
    site.ui("linked", "");
    assert_eq!(site.publish("new"), 0);
    assert_eq!(
        site.release(),
        [
            "assets/index-main.js",
            "batches.json",
            "index.html",
            "plan.json",
            "telemetry.json"
        ]
    );
    assert!(site.alerts()[0].contains("unusable build output"));
}

#[test]
fn an_unchanged_ui_is_not_built_again_and_a_stopped_build_is_cleared() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    assert_eq!(site.publish("one"), 0);
    site.write("private/web-builds/.tmp-stopped/ui/partial", "");
    assert_eq!(site.publish("two"), 0);
    assert_eq!(site.npm_calls(), 2);
    assert!(!site.path("private/web-builds/.tmp-stopped").exists());
    assert_eq!(site.served("plan.json").unwrap(), plan("two"));
    site.ui("src/main.js", "changed");
    assert_eq!(site.publish("three"), 0);
    assert_eq!(site.npm_calls(), 4);
    assert_eq!(site.served("assets/index-changed.js").unwrap(), "changed");
}

#[test]
fn a_broken_or_missing_npm_serves_the_last_good_build_with_fresh_data() {
    if !jail_starts() {
        return;
    }
    let mut site = Fixture::new();
    assert_eq!(site.publish("one"), 0);
    site.ui("src/main.js", "newer");
    site.ui("broken", "");
    for marker in ["two", "three"] {
        assert_eq!(site.publish(marker), 0);
        assert_eq!(
            site.served("index.html").unwrap().trim(),
            built_page("main")
        );
        assert_eq!(site.served("plan.json").unwrap(), plan(marker));
    }
    assert_eq!(site.alerts().len(), 1);
    assert!(site.alerts()[0].contains("npm ci --ignore-scripts failed"));
    assert!(site.alerts()[0].contains("last good build"));

    fs::remove_file(site.path("private/render-tree/ui/broken")).unwrap();
    fs::create_dir(site.path("empty")).unwrap();
    let empty = site.path("empty").display().to_string();
    site.env.insert("PATH".into(), empty);
    assert_eq!(site.publish("four"), 0);
    assert_eq!(site.served("plan.json").unwrap(), plan("four"));
    assert_eq!(site.alerts().len(), 2);
    assert!(site.alerts()[1].contains("npm is not installed"));
}

#[test]
fn without_any_build_nothing_is_switched_and_the_alert_says_so() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.ui("broken", "");
    assert_eq!(site.publish("one"), 1);
    assert_eq!(site.publish("one"), 1);
    assert!(!site.cfg.out.join("site").exists());
    assert_eq!(site.alerts().len(), 1);
    assert!(site.alerts()[0].contains("not switched"));
}

/// A tree without the interface has nothing that could fail.
#[test]
fn a_tree_without_an_interface_is_reported_without_failing() {
    let site = Fixture::new();
    fs::remove_dir_all(site.cfg.export().join("ui")).unwrap();
    assert_eq!(site.publish("one"), 0);
    assert!(!site.cfg.out.join("site").exists());
    assert!(site.alerts()[0].contains("no interface"));
}

#[test]
fn npm_sees_no_token_and_runs_at_low_priority() {
    if !jail_starts() {
        return;
    }
    let mut site = Fixture::new();
    site.write("private/npm-home/.npmrc", "left over");
    for name in ["GH_TOKEN", "GITHUB_TOKEN", "PG_TOKEN_FILE", "NPM_TOKEN"] {
        site.env.insert(name.into(), "secret".into());
    }
    assert_eq!(site.publish("one"), 0);
    let seen = site.record("npm-env");
    assert!(seen.contains("PLANGRAPH_BUILD_SHA=0123456789\n"));
    for line in seen.lines() {
        let name = line.split_once('=').unwrap().0;
        assert!(
            [
                "PATH",
                "HOME",
                "PLANGRAPH_BUILD_SHA",
                "npm_config_cache",
                "npm_config_userconfig",
                "npm_config_globalconfig",
                "PWD",
                "SHLVL",
                "_",
                "OLDPWD"
            ]
            .contains(&name),
            "{name}"
        );
    }
    let held = site.record("npm-home-held");
    assert_eq!(held, "", "npm gets an empty home of its own");
    let nice = site.record("npm-nice");
    let steps: Vec<i32> = nice.lines().map(|line| line.parse().unwrap()).collect();
    assert!(
        steps.len() == 2 && steps.iter().all(|nice| *nice >= 15),
        "{steps:?}"
    );
}

#[test]
fn a_build_that_hangs_is_stopped_with_everything_it_started() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.ui("slow", "");
    let mut web = site.web();
    web.npm.limit = Duration::from_secs(2);
    let start = Instant::now();
    assert_eq!(site.publish_with(&web, "one"), 1);
    assert!(start.elapsed() < Duration::from_secs(15));
    assert!(site.alerts()[0].contains("did not end in time"));
    assert_eq!(site.npm_calls(), 1);
    // The child in a session of its own would write this a second after the limit.
    assert!(site.path("private/npm-cache/started").exists());
    std::thread::sleep(Duration::from_secs(3));
    assert!(!site.path("private/npm-cache/survived").exists());
    assert_eq!(site.scratch_left(), 0);
}

/// The one cached build and the name the cache gives as the last good one.
fn cache(site: &Fixture) -> (Vec<String>, String) {
    let root = site.path("private/web-builds");
    let mut builds: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    builds.sort();
    (builds, fs::read_to_string(root.join("last")).unwrap())
}

#[test]
fn an_incomplete_build_is_refused_and_the_last_good_one_stays_cached() {
    if !jail_starts() {
        return;
    }
    for flaw in ["empty", "nobundle", "noworker", "nostyle"] {
        let site = Fixture::new();
        assert_eq!(site.publish("one"), 0);
        let good = cache(&site);
        site.ui(flaw, "");
        assert_eq!(site.publish("two"), 0, "{flaw}");
        assert_eq!(
            site.served("index.html").unwrap().trim(),
            built_page("main"),
            "{flaw}"
        );
        assert_eq!(site.served("plan.json").unwrap(), plan("two"), "{flaw}");
        assert_eq!(cache(&site), good, "{flaw}");
        assert!(site.alerts()[0].contains("last good build"), "{flaw}");
    }
}

#[test]
fn a_file_of_another_kind_refuses_the_build_by_its_name() {
    if !jail_starts() {
        return;
    }
    for name in [
        "plan.json",
        "robots.txt",
        "assets/data.json",
        "assets/index.js.map",
    ] {
        let site = Fixture::new();
        assert_eq!(site.publish("one"), 0);
        site.ui("extra", &format!("{name}\n"));
        assert_eq!(site.publish("two"), 0, "{name}");
        assert_eq!(
            site.release(),
            [
                "assets/index-main.js",
                "batches.json",
                "index.html",
                "plan.json",
                "telemetry.json"
            ]
        );
        assert!(
            site.alerts().iter().any(|alert| alert.contains(name)),
            "{name}: {:?}",
            site.alerts()
        );
    }
    let site = Fixture::new();
    site.ui(
        "extra",
        "assets/a.css\nassets/b.woff2\nassets/c.svg\nassets/d.png\n",
    );
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.release().len(), 9);
}

/// The retained interface can publish batch data alongside all allowed asset types.
#[test]
fn the_release_with_extra_assets_includes_batch_data() {
    let site = Fixture::new();
    site.seed();
    fs::remove_file(site.cfg.export().join("ui/package-lock.json")).unwrap();
    for asset in ["a.css", "b.woff2", "c.svg", "d.png"] {
        site.write(&format!("private/web-builds/0a/assets/{asset}"), "fixture");
    }
    assert_eq!(site.publish("one"), 0);
    assert_eq!(
        site.release(),
        [
            "assets/a.css",
            "assets/b.woff2",
            "assets/c.svg",
            "assets/d.png",
            "assets/index-main.js",
            "batches.json",
            "index.html",
            "plan.json",
            "telemetry.json",
        ]
    );
}

#[test]
fn a_failed_build_is_tried_again_only_after_an_hour() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    assert_eq!(site.publish("one"), 0);
    site.ui("broken", "");
    assert_eq!(site.publish("two"), 0);
    let tried = site.npm_calls();
    assert_eq!(site.publish("three"), 0);
    assert_eq!(site.npm_calls(), tried);
    assert_eq!(site.served("plan.json").unwrap(), plan("three"));
    let record = fs::OpenOptions::new()
        .write(true)
        .open(site.path("private/web-builds/failed"))
        .unwrap();
    record
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3601))
        .unwrap();
    assert_eq!(site.publish("four"), 0);
    assert_eq!(site.npm_calls(), tried + 1);
}

/// Harms the one kept build: an empty page, a lost bundle, a file of another kind.
fn harm(site: &Fixture, name: &str, text: Option<&str>) {
    let root = site.path("private/web-builds").join(cache(site).1);
    match text {
        Some(text) => fs::write(root.join(name), text).unwrap(),
        None => fs::remove_file(root.join(name)).unwrap(),
    }
}

#[test]
fn a_kept_build_is_checked_like_a_fresh_one() {
    if !jail_starts() {
        return;
    }
    for (name, text) in [
        ("index.html", Some("<html></html>")),
        ("assets/index-main.js", None),
        ("assets/stray.map", Some("x")),
    ] {
        let site = Fixture::new();
        assert_eq!(site.publish("one"), 0);
        harm(&site, name, text);
        assert_eq!(site.publish("two"), 0, "{name}");
        assert_eq!(site.npm_calls(), 4, "{name}: the source is built anew");
        assert_eq!(
            site.served("index.html").unwrap().trim(),
            built_page("main")
        );

        // As the last good build of a source that fails, it counts as absent too.
        harm(&site, name, text);
        site.ui("broken", "");
        assert_eq!(site.publish("three"), 1, "{name}");
        assert_eq!(site.served("plan.json").unwrap(), plan("two"), "{name}");
        assert!(site.alerts()[0].contains("not switched"), "{name}");
    }
}
