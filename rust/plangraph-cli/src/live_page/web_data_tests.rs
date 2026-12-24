use super::*;

const AGENTS: &str = "home/.local/state/plangraph/agents-view.json";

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
