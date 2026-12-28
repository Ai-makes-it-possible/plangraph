use super::*;

pub(super) const AGENTS: &str = "home/.local/state/plangraph/agents-view.json";

#[test]
fn a_word_added_to_the_scrub_policy_after_the_collection_is_masked() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.write(AGENTS, r#"{"hosts":[{"host":"quiet-falcon"}]}"#);
    assert_eq!(site.publish("one"), 0);
    assert!(site.served("agents.json").unwrap().contains("quiet-falcon"));
    site.write("scrub-words", "quiet-falcon\n");
    assert_eq!(site.publish("two"), 0);
    let served = site.served("agents.json").unwrap();
    assert!(!served.contains("quiet-falcon"), "{served}");
    assert!(served.contains("[masked]"));
}

#[test]
fn a_failed_publication_step_leaves_the_agents_out_and_says_so() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.write(AGENTS, r#"{"hosts":[]}"#);
    site.write("home/spawnd-broken", "");
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.served("agents.json"), None);
    assert!(site.alerts()[0].contains("agents.json"));
}

/// The interface shows nothing without the plan, so a page without it must not be switched in.
#[test]
fn without_a_readable_plan_the_interface_is_not_switched() {
    if !jail_starts() {
        return;
    }
    for page in [
        "<html>no element</html>".to_owned(),
        format!("<html>{SNAPSHOT}{{}}</script></html>"),
        format!(r#"<html>{SNAPSHOT}{{"items":7}}</script></html>"#),
        format!("<html>{SNAPSHOT}[[]]</script></html>"),
    ] {
        let site = Fixture::new();
        assert_eq!(site.publish("one"), 0);
        site.write("other.html", &page);
        let code = publish(&site.cfg, &site.web(), &site.path("other.html"), &|alert| {
            site.alerts.borrow_mut().push(alert.to_owned());
            true
        });
        assert_eq!(code, 1, "{page}");
        assert_eq!(site.served("plan.json").unwrap(), plan("one"), "{page}");
        assert!(site.alerts()[0].contains("plan.json"), "{page}");
    }
}

/// Two state folders share one site, so the lock belongs to the site.
#[test]
fn a_publication_waits_for_the_lock_beside_the_site() {
    let mut site = Fixture::new();
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    let web = site.web();
    let cfg = &site.cfg;
    let page = site.path("waiting.html");
    fs::write(&page, rendered("one")).unwrap();
    let held = crate::atomic::lock(&cfg.out.join("web-release")).unwrap();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| publish(cfg, &web, &page, &|_| true));
        std::thread::sleep(Duration::from_millis(600));
        assert!(!cfg.out.join("site/current").exists());
        drop(held);
        assert_eq!(waiting.join().unwrap(), 0);
    });
    assert!(cfg.out.join("site/current").exists());
}

#[test]
fn the_release_holds_the_settings_of_a_tree_that_lists_them() {
    let mut site = Fixture::new();
    // The old page needs no build, so this also runs where no jail starts.
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    site.write("scrub-words", "");
    assert_eq!(site.publish("one"), 0);
    assert_eq!(site.served("settings.json"), None);
    site.write(
        "private/render-tree/configuration/settings-page.toml",
        "schema = 1\n[[source]]\nfile = \"agents.json\"\nformat = \"agents\"\nhosts = \"{1}\"\n\
         projects = \"all\"\nsetting = [{ key = \"*.places\", subject = \"Places\", name = \"Places of {1}\" }]\n",
    );
    site.write(AGENTS, r#"{"hosts":[{"host":"quiet-falcon"}]}"#);
    assert_eq!(site.publish("two"), 0);
    let served = site.served("settings.json").unwrap();
    assert!(served.contains("Places of quiet-falcon"), "{served}");
    // The host names are those of the published list, which the word list masks.
    site.write("scrub-words", "quiet-falcon\n");
    assert_eq!(site.publish("three"), 0);
    let served = site.served("settings.json").unwrap();
    assert!(!served.contains("quiet-falcon"), "{served}");
}

/// The repository's own list, over an installed receivers table that names private projects.
pub(super) fn receivers() -> Fixture {
    let mut site = Fixture::new();
    // The old page needs no build, so this also runs where no jail starts.
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    site.write(
        "private/render-tree/configuration/settings-page.toml",
        include_str!("../../../../configuration/settings-page.toml"),
    );
    site.write(
        "home/.config/plangraph/owner-web.toml",
        "default_receiver = \"quiet-falcon-lead\"\nstart_order = [\"silent-otter\"]\n\
         [receivers]\nquiet-falcon = \"quiet-falcon-lead\"\nsilent-otter = \"silent-otter-lead\"\n",
    );
    site
}

/// Whether any release folder holds settings, served or kept.
fn releases_with_settings(site: &Fixture) -> usize {
    fs::read_dir(site.cfg.out.join("site/releases"))
        .unwrap()
        .filter(|release| {
            let release = release.as_ref().unwrap().path();
            release.join("settings.json").exists()
        })
        .count()
}

#[test]
fn a_private_receiver_name_stands_nowhere_in_the_published_settings() {
    let site = receivers();
    site.write("scrub-words", "quiet-falcon\nsilent-otter\n");
    assert_eq!(site.publish("one"), 0);
    let served = site.served("settings.json").unwrap();
    for word in ["quiet-falcon", "silent-otter"] {
        assert!(!served.contains(word), "{served}");
    }
    assert!(served.contains("Who takes the answers of project [redacted]"));
    let document: serde_json::Value = serde_json::from_str(&served).unwrap();
    let ids: Vec<&str> = document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    let unique: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
}

#[test]
fn without_a_readable_word_list_no_settings_are_published_and_old_ones_are_withdrawn() {
    for broken in [None, Some("re:[\n")] {
        let site = receivers();
        site.write("scrub-words", "# nothing private yet\n");
        assert_eq!(site.publish("one"), 0);
        assert!(site
            .served("settings.json")
            .unwrap()
            .contains("quiet-falcon"));
        match broken {
            Some(text) => site.write("scrub-words", text),
            None => fs::remove_file(site.path("scrub-words")).unwrap(),
        }
        // A publication that stops before it composes a release withdraws them all the same.
        let code = publish(&site.cfg, &site.web(), &site.path("absent.html"), &|_| true);
        assert_eq!((code, releases_with_settings(&site)), (1, 0), "{broken:?}");
        assert_eq!(site.publish("two"), 0);
        assert_eq!(site.served("settings.json"), None, "{broken:?}");
        assert_eq!(releases_with_settings(&site), 0, "{broken:?}");
        let alerts = site.alerts();
        assert!(
            alerts.iter().any(|alert| alert.contains("settings.json")),
            "{alerts:?}"
        );
    }
}

/// The published row of this id.
fn published_row(site: &Fixture, id: &str) -> serde_json::Value {
    let served = site.served("settings.json").unwrap();
    let document: serde_json::Value = serde_json::from_str(&served).unwrap();
    let rows = document["settings"].as_array().unwrap();
    let found = rows.iter().find(|row| row["id"] == id);
    found
        .unwrap_or_else(|| panic!("no {id} in {served}"))
        .clone()
}

#[test]
fn without_an_alarm_item_the_settings_name_the_one_the_publisher_takes() {
    let mut site = receivers();
    site.write("scrub-words", "");
    // Set to nothing means unset, as the publisher reads it.
    for value in [None, Some("")] {
        if let Some(value) = value {
            site.env.insert("PLANGRAPH_ALARM_ITEM".into(), value.into());
        }
        assert_eq!(site.publish("one"), 0);
        let row = published_row(
            &site,
            "deploy/systemd/render.env.example#PLANGRAPH_ALARM_ITEM",
        );
        assert_eq!(row["running"], crate::live_page::STUCK_ITEM, "{value:?}");
        assert_eq!(row["in_force"], "yes", "{value:?}");
    }
}

#[test]
fn a_value_read_on_this_computer_names_the_computer() {
    let site = receivers();
    site.write("scrub-words", "");
    site.write(
        "home/.config/plangraph/hosts.json",
        r#"{"version":1,"self":"alpha","hosts":[{"id":"alpha","aliases":[]}]}"#,
    );
    site.write(
        "private/render-tree/deploy/systemd/pg-feeder.timer",
        "[Timer]\nOnUnitActiveSec=2min\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        site.path("bin/systemctl"),
        "#!/bin/sh\nprintf '%s\\n' LoadState=loaded ActiveState=active \
         'TimersMonotonic={ OnUnitActiveUSec=2min ; next_elapse=0 }'\n",
    );
    assert_eq!(site.publish("one"), 0);
    for id in [
        "deploy/systemd/render.env.example#PLANGRAPH_WEB_MAIN",
        "deploy/systemd/pg-feeder.timer#Timer.OnUnitActiveSec",
    ] {
        let row = published_row(&site, id);
        assert_eq!(row["seen_on"], "alpha", "{row}");
    }
    let unread = published_row(&site, "deploy/systemd/owner-web.toml.example#proxy_uid");
    assert_eq!(unread["seen_on"], serde_json::Value::Null, "{unread}");
}

/// Receivers whose project names stand only as keys, where an anchored word finds them.
fn anchored() -> Fixture {
    let site = receivers();
    site.write(
        "home/.config/plangraph/owner-web.toml",
        "default_receiver = \"lead-one\"\n\
         [receivers]\nquiet-falcon = \"lead-two\"\nsilent-otter = \"lead-three\"\n",
    );
    site
}

const ANCHORED: &str = "re:^quiet-falcon$\nre:^silent-otter$\n";

fn published_without_names(site: &Fixture) -> String {
    let served = site.served("settings.json").unwrap();
    for word in ["quiet-falcon", "silent-otter"] {
        assert!(!served.contains(word), "{word} in {served}");
    }
    served
}

#[test]
fn an_anchored_private_word_masks_a_name_in_every_label_and_id() {
    let mut site = anchored();
    site.env
        .insert("PLANGRAPH_HOST_NAME".into(), "quiet-falcon".into());
    site.write(
        "private/render-tree/configuration/hosts/quiet-falcon.toml",
        "writer_places = 2\n",
    );
    site.write(
        "home/.config/plangraph/feeder-live.toml",
        "projects = [\"quiet-falcon\", \"silent-otter\"]\n",
    );
    site.write("scrub-words", ANCHORED);
    assert_eq!(site.publish("one"), 0);
    let served = published_without_names(&site);
    assert!(served.contains("Who takes the answers of project [redacted]"));
}

#[test]
fn rows_kept_from_an_earlier_publication_are_masked_by_the_current_anchored_words() {
    let site = anchored();
    site.write("scrub-words", "");
    assert_eq!(site.publish("one"), 0);
    assert!(site
        .served("settings.json")
        .unwrap()
        .contains("quiet-falcon"));
    site.write("scrub-words", ANCHORED);
    // The file cannot be read now, so its rows are those of the publication before.
    site.write("home/.config/plangraph/owner-web.toml", "broken[");
    assert_eq!(site.publish("two"), 0);
    let served = published_without_names(&site);
    assert!(served.contains("the file could not be read"), "{served}");
}

#[test]
fn the_name_of_a_computer_that_is_an_address_is_published_nowhere() {
    let mut site = receivers();
    site.write("scrub-words", "");
    site.env
        .insert("PLANGRAPH_HOST_NAME".into(), "192.0.2.7".into());
    site.write(
        "private/render-tree/configuration/hosts/192.0.2.7.toml",
        "writer_places = 2\n",
    );
    site.write(
        "private/render-tree/deploy/feeder/policy.toml",
        "landing_backlog_max = 4\n",
    );
    let at = chrono::Utc::now().to_rfc3339();
    let answered = serde_json::json!({"host":"192.0.2.9","readable":true,"stale":false,
        "collected_at":at,"last_contact_at":at,"agents":[],
        "resources":{"places":{"allowed":2}}});
    site.write(AGENTS, &format!("{{\"hosts\":[{answered}]}}"));
    let tick = serde_json::json!({"at":at,"host":"192.0.2.8","dry_run":false,
        "limits":{"landing_backlog":{"limit":4}}});
    site.write(
        "home/.local/state/plangraph/feeder/events.jsonl",
        &format!("{tick}\n"),
    );
    assert_eq!(site.publish("one"), 0);
    let served = site.served("settings.json").unwrap();
    assert!(!served.contains("192.0.2."), "{served}");
    let reported = published_row(&site, "deploy/feeder/policy.toml#landing_backlog_max");
    assert_eq!(reported["seen_on"], "hidden", "{reported}");
}

#[test]
fn withdrawal_removes_nothing_outside_the_release_folders() {
    for linked in ["site/releases/stale", "site/releases"] {
        let site = receivers();
        site.write("scrub-words", "");
        assert_eq!(site.publish("one"), 0);
        let releases = site.cfg.out.join("site/releases");
        // What the link leads to holds a file of this name that is someone else's.
        let other = if linked == "site/releases" {
            fs::rename(&releases, site.path("aside")).unwrap();
            site.write("other/held/settings.json", "mine");
            symlink(site.path("other"), &releases).unwrap();
            site.path("other/held/settings.json")
        } else {
            site.write("other/settings.json", "mine");
            symlink(site.path("other"), releases.join("stale")).unwrap();
            site.path("other/settings.json")
        };
        fs::remove_file(site.path("scrub-words")).unwrap();
        publish(&site.cfg, &site.web(), &site.path("absent.html"), &|_| true);
        assert_eq!(fs::read_to_string(other).unwrap(), "mine", "{linked}");
        if linked != "site/releases" {
            let held = fs::read_dir(&releases).unwrap().filter(|release| {
                let release = release.as_ref().unwrap();
                release.file_type().unwrap().is_dir()
                    && release.path().join("settings.json").exists()
            });
            assert_eq!(held.count(), 0);
        }
    }
}

#[test]
fn a_word_list_lost_during_a_publication_withdraws_the_kept_settings_too() {
    let site = receivers();
    site.write("scrub-words", "");
    site.write(AGENTS, r#"{"hosts":[]}"#);
    assert_eq!(site.publish("one"), 0);
    assert_eq!(releases_with_settings(&site), 1);
    // The publication step of the agent list runs after the first read of the words.
    pg_worker_core::executable_test_support::write_executable(
        site.path("bin/pg-spawnd"),
        "#!/bin/sh\nrm -f \"$PLANGRAPH_SCRUB_WORDS\"\nprintf '%s\\n' '{\"hosts\":[]}'\n",
    );
    assert_eq!(site.publish("two"), 0);
    assert_eq!(site.served("settings.json"), None);
    assert_eq!(releases_with_settings(&site), 0);
}

#[test]
fn a_computers_own_file_is_read_where_the_running_service_reads_it() {
    let mut site = receivers();
    site.write("scrub-words", "");
    let registry = |runs: u8| {
        format!(
            r#"{{"version":1,"self":"alpha","hosts":[{{"id":"alpha","aliases":[],"caps":{{"max_runs":{runs}}}}}]}}"#
        )
    };
    let current = site.path("private/site-current.toml").display().to_string();
    let xdg = site.path("xdg").display().to_string();
    site.env.insert("XDG_CONFIG_HOME".into(), xdg);
    site.env.insert("PLANGRAPH_SITE_CONFIG".into(), current);
    for (name, text) in [
        ("home/.config/plangraph/hosts.json", registry(3)),
        ("xdg/plangraph/hosts.json", registry(7)),
        (
            "xdg/plangraph/owner-web.toml",
            "default_receiver = \"current-lead\"\n".into(),
        ),
        (
            "home/.config/plangraph/work-mode.json",
            r#"{"work_mode":"batch"}"#.into(),
        ),
        (
            "xdg/plangraph/work-mode.json",
            r#"{"work_mode":"piecewise"}"#.into(),
        ),
        (
            "home/.config/plangraph/site.toml",
            "[keeper]\ntimeout_s = 3\n".into(),
        ),
        (
            "private/site-current.toml",
            "[keeper]\ntimeout_s = 9\n".into(),
        ),
    ] {
        site.write(name, &text);
    }
    assert_eq!(site.publish("one"), 0);
    for (id, value) in [
        ("hosts.json#hosts.alpha.caps.max_runs", "7"),
        (
            "deploy/systemd/owner-web.toml.example#default_receiver",
            "current-lead",
        ),
        ("work-mode.json#work_mode", "piecewise"),
        ("examples/site.toml.example#keeper.timeout_s", "9"),
    ] {
        assert_eq!(published_row(&site, id)["value"], value, "{id}");
    }
}

#[test]
fn the_release_holds_the_data_files_of_each_reader() {
    if !jail_starts() {
        return;
    }
    let mut site = Fixture::new();
    site.write("groups.json", r#"{"schema":1,"groups":[]}"#);
    site.write("readers.toml", "[readers]\nguest = [\"demo\"]\n");
    let readers = site.path("readers.toml").display().to_string();
    site.env.insert("PLANGRAPH_WEB_READERS".into(), readers);
    assert_eq!(site.publish("one"), 0);
    for name in ["plan.json", "groups.json"] {
        assert!(
            site.served(&format!("readers/guest/{name}")).is_some(),
            "{name}"
        );
    }
    assert!(site.alerts().is_empty(), "{:?}", site.alerts());
    // A file of readers that cannot be used is said, and the release goes on without them.
    site.write("readers.toml", "[readers");
    assert_eq!(site.publish("two"), 0);
    assert_eq!(site.served("readers/guest/plan.json"), None);
    assert!(site.alerts()[0].contains("readers"));
}

#[test]
fn side_data_keeps_the_stamp_after_keeper_becomes_unreadable_and_publishes_missing_telemetry() {
    let mut site = Fixture::new();
    site.env
        .insert("PG_URL".into(), "http://127.0.0.1:1".into());
    // The production client fails before opening a socket when the token cannot be read.
    site.env.insert(
        "PG_TOKEN_FILE".into(),
        site.path("absent").display().to_string(),
    );
    site.write(
        "private/keeper-read.json",
        r#"{"seq":43899,"head":"same","at":"2026-12-25T04:57:00Z"}"#,
    );
    let html = format!(
        r#"{SNAPSHOT}{{"items":[],"head_seq":43899,"head":"same","generated":"2026-12-25T04:42:11Z"}}</script>"#
    );
    let mut files = Files::new();
    assert!(data(&site.cfg, &site.web(), &html, &mut files)
        .unwrap()
        .is_empty());
    let plan: serde_json::Value = serde_json::from_slice(&files["plan.json"]).unwrap();
    assert_eq!(plan["keeper_read_at"], "2026-12-25T04:57:00Z");
    assert_eq!(plan["generated"], "2026-12-25T04:42:11Z");
    let telemetry: serde_json::Value = serde_json::from_slice(&files["telemetry.json"]).unwrap();
    let charts = telemetry["charts"].as_array().unwrap();
    assert_eq!(charts.len(), 11);
    assert!(charts
        .iter()
        .all(|chart| chart["series"] == serde_json::json!([])));
    assert!(files["telemetry.json"].len() < 300_000);
}
