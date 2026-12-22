use super::*;
use std::time::Instant;

#[test]
fn a_link_in_the_build_output_is_never_served() {
    let site = Fixture::new();
    assert_eq!(site.publish("old"), 0);
    site.ui("linked", "");
    assert_eq!(site.publish("new"), 0);
    assert_eq!(
        site.release(),
        ["assets/index-abc.js", "index.html", "plan.json"]
    );
    assert!(site.alerts()[0].contains("unusable build output"));
}

#[test]
fn an_unchanged_ui_is_not_built_again_and_a_stopped_build_is_cleared() {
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
    assert_eq!(site.served("assets/index-abc.js").unwrap(), "changed");
}

#[test]
fn a_broken_or_missing_npm_serves_the_last_good_build_with_fresh_data() {
    let mut site = Fixture::new();
    assert_eq!(site.publish("one"), 0);
    site.ui("src/main.js", "newer");
    site.ui("broken", "");
    for marker in ["two", "three"] {
        assert_eq!(site.publish(marker), 0);
        assert_eq!(site.served("assets/index-abc.js").unwrap(), "main");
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
    let mut site = Fixture::new();
    for name in ["GH_TOKEN", "GITHUB_TOKEN", "PG_TOKEN_FILE", "NPM_TOKEN"] {
        site.env.insert(name.into(), "secret".into());
    }
    assert_eq!(site.publish("one"), 0);
    let seen = fs::read_to_string(site.path("home/npm-env")).unwrap();
    assert!(seen.contains("PLANGRAPH_BUILD_SHA=0123456789\n"));
    for line in seen.lines() {
        let name = line.split_once('=').unwrap().0;
        assert!(
            [
                "PATH",
                "HOME",
                "PLANGRAPH_BUILD_SHA",
                "PWD",
                "SHLVL",
                "_",
                "OLDPWD"
            ]
            .contains(&name),
            "{name}"
        );
    }
    let nice = fs::read_to_string(site.path("home/npm-nice")).unwrap();
    assert!(nice.trim().parse::<i32>().unwrap() >= 10);
}

#[test]
fn a_build_that_hangs_is_stopped() {
    let site = Fixture::new();
    site.ui("slow", "");
    let mut web = site.web();
    web.npm.limit = Duration::from_secs(1);
    let start = Instant::now();
    assert_eq!(site.publish_with(&web, "one"), 1);
    assert!(start.elapsed() < Duration::from_secs(15));
    assert!(site.alerts()[0].contains("did not end in time"));
}
