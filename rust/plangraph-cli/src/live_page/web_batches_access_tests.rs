use super::*;
use crate::live_page::web_batches::{FILE, SETTING};

/// The retained interface gives the publisher a complete release without building the UI.
fn batch_site() -> Fixture {
    let site = Fixture::new();
    cached_interface(&site);
    site.write("scrub-words", "");
    for asset in ["a.css", "b.woff2", "c.svg", "d.png"] {
        site.write(&format!("private/web-builds/0a/assets/{asset}"), "fixture");
    }
    site
}

#[test]
fn batch_owner_file_lifecycle_requires_opt_in() {
    let mut site = batch_site();
    for (mode, present) in [
        (None, false),
        (Some("unexpected"), false),
        (Some("on"), true),
    ] {
        if let Some(mode) = mode {
            site.env.insert(SETTING.into(), mode.into());
        }
        assert_eq!(site.publish("batch"), 0);
        assert_eq!(site.served(FILE).is_some(), present, "{mode:?}");
    }
    let assets = ["a.css", "b.woff2", "c.svg", "d.png"].map(|name| format!("assets/{name}"));
    let files = [
        "assets/index-main.js",
        FILE,
        "index.html",
        "plan.json",
        "telemetry.json",
    ];
    let expected: Vec<_> = assets.into_iter().chain(files.map(str::to_owned)).collect();
    assert_eq!(site.release(), expected);
}

#[test]
fn batch_owner_file_lifecycle_withdraws_all_releases_before_failure() {
    for lost_words in [false, true] {
        let mut site = batch_site();
        site.env.insert(SETTING.into(), "on".into());
        assert_eq!(site.publish("enabled"), 0);
        assert_eq!(site.publish("kept"), 0);
        assert!(site.served(FILE).is_some());
        if lost_words {
            fs::remove_file(site.path("scrub-words")).unwrap();
        } else {
            site.env.insert(SETTING.into(), "off".into());
        }
        assert_eq!(
            publish(&site.cfg, &site.web(), &site.path("absent.html"), &|_| true),
            1
        );
        assert!(
            fs::read_dir(site.cfg.out.join("site/releases"))
                .unwrap()
                .all(|release| { !release.unwrap().path().join(FILE).exists() }),
            "batch evidence was kept after lost_words={lost_words}"
        );
    }
}
