use super::*;
use pg_page_check::GRAPH_LIBRARIES;
use std::{cell::RefCell, os::unix::fs::symlink};

#[path = "../../../test_support/jail.rs"]
pub(in crate::live_page) mod host;
#[path = "web_stub_tests.rs"]
pub(in crate::live_page) mod stubs;
use host::jail_starts;
use stubs::{install_npm, make_read_only, open_folder, NPM, SPAWND};

#[path = "web_build_tests.rs"]
mod build;
#[path = "web_deployment_release_tests.rs"]
mod deployment_release;
#[path = "web_jail_tests.rs"]
mod jail;
#[path = "web_owner_release_tests.rs"]
mod owner_release;
#[path = "web_settings_receipts_tests.rs"]
mod settings_receipts;
#[path = "web_data_tests.rs"]
mod switch;
#[path = "web_telemetry_release_tests.rs"]
mod telemetry_release;

const PAGE: &str =
    r#"<html><div id="root"></div><script src="./assets/index-@@.js"></script></html>"#;

/// The page the fixture's build writes for the given content of `src/main.js`.
fn built_page(word: &str) -> String {
    PAGE.replace("@@", word)
}

struct Fixture {
    root: tempfile::TempDir,
    env: BTreeMap<String, String>,
    cfg: Config,
    alerts: RefCell<Vec<String>>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name).display().to_string();
        let env: BTreeMap<String, String> = [
            ("PLANGRAPH_OUT", path("out")),
            ("PLANGRAPH_LIVE_TREE", path("live")),
            ("PLANGRAPH_STATE", path("private/state.json")),
            ("PLANGRAPH_REPO", "owner/repo".into()),
            ("PLANGRAPH_GH_TOKEN_FILE", path("token")),
            ("PLANGRAPH_WEB_GROUPS", path("groups.json")),
            ("PLANGRAPH_BUILD_SHA", "0123456789abcdef".into()),
            ("PLANGRAPH_SCRUB_WORDS", path("scrub-words")),
            ("HOME", path("home")),
            (
                "PATH",
                format!("{}:{}:/usr/bin:/bin", path("node/bin"), path("bin")),
            ),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into();
        let cfg = Config::read(&env).unwrap();
        for dir in ["out", "home/.local/state/plangraph", "bin"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for library in GRAPH_LIBRARIES {
            for (source, name) in library.files() {
                let original = cfg.export().join(source);
                fs::create_dir_all(original.parent().unwrap()).unwrap();
                fs::write(original, name).unwrap();
            }
        }
        install_npm(&root.path().join("node"), NPM);
        pg_worker_core::executable_test_support::write_executable(
            root.path().join("bin/pg-spawnd"),
            SPAWND,
        );
        let fixture = Self {
            root,
            env,
            cfg,
            alerts: RefCell::default(),
        };
        for (name, text) in [
            ("package-lock.json", "{}"),
            ("index.html", PAGE),
            ("src/main.js", "main"),
            ("tests/support.js", "INVENTED"),
        ] {
            fixture.write(&format!("private/render-tree/ui/{name}"), text);
        }
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn ui(&self, name: &str, text: &str) {
        self.write(&format!("private/render-tree/ui/{name}"), text);
    }

    fn web(&self) -> Web {
        Web::read(&self.env).unwrap()
    }

    fn publish_with(&self, web: &Web, marker: &str) -> i32 {
        let page = self.path("staged.html");
        fs::write(&page, rendered(marker)).unwrap();
        publish(&self.cfg, web, &page, &|message| {
            self.alerts.borrow_mut().push(message.to_owned());
            true
        })
    }

    fn publish(&self, marker: &str) -> i32 {
        self.publish_with(&self.web(), marker)
    }

    fn served(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.cfg.out.join("site/current").join(name)).ok()
    }

    /// Every file of the served release.
    fn release(&self) -> Vec<String> {
        let mut files = Files::new();
        let current = fs::canonicalize(self.cfg.out.join("site/current")).unwrap();
        web_source::tree(&current, "", &[], "release", &mut files).unwrap();
        files.into_keys().collect()
    }

    /// What the stand-in npm noted under this name; nothing when it noted nothing.
    fn record(&self, name: &str) -> String {
        fs::read_to_string(self.path("private/npm-cache").join(name)).unwrap_or_default()
    }

    fn npm_calls(&self) -> usize {
        self.record("npm-calls").lines().count()
    }

    fn alerts(&self) -> Vec<String> {
        self.alerts.borrow().clone()
    }

    /// A last good build, put there without npm or a jail.
    fn seed(&self) {
        self.write("private/web-builds/0a/index.html", &built_page("main"));
        self.write("private/web-builds/0a/assets/index-main.js", "main");
        self.write("private/web-builds/last", "0a");
    }

    /// How many build folders are left in the cache.
    fn scratch_left(&self) -> usize {
        fs::read_dir(self.path("private/web-builds"))
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with(".tmp-")
            })
            .count()
    }
}

fn plan(marker: &str) -> String {
    format!(r#"{{"items":[],"title":"<{marker}"}}"#)
}

fn rendered(marker: &str) -> String {
    let tags = GRAPH_LIBRARIES.map(|library| library.cdn_tag()).join("");
    format!(
        "<html>{SNAPSHOT}{}</script>{tags}<script>page</script></html>",
        plan(marker)
    )
}

#[test]
fn the_release_holds_the_interface_and_the_named_data_and_nothing_invented() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    site.write("groups.json", r#"{"groups":[]}"#);
    site.write(
        "home/.local/state/plangraph/agents-view.json",
        r#"{"hosts":[]}"#,
    );
    site.write("out/pull-requests.json", r#"{"pulls":[]}"#);
    site.write("out/kg-export.json", r#"{"enabled":false}"#);
    site.write("out/render.env", "TOKEN=x");
    assert_eq!(site.publish("one"), 0);
    assert_eq!(
        site.release(),
        [
            "agents.json",
            "assets/index-main.js",
            "batches.json",
            "groups.json",
            "index.html",
            "kg-export.json",
            "plan.json",
            "pull-requests.json",
            "telemetry.json",
        ]
    );
    assert_eq!(
        site.served("index.html").unwrap().trim(),
        built_page("main")
    );
    assert_eq!(site.served("plan.json").unwrap(), plan("one"));
    for name in site.release() {
        let text = site.served(&name).unwrap();
        assert!(
            !text.contains("sample") && !text.contains("INVENTED"),
            "{name}"
        );
    }
    assert!(site.alerts().is_empty(), "{:?}", site.alerts());
}

#[test]
fn missing_data_is_left_out_and_a_file_that_is_no_object_is_reported_once() {
    if !jail_starts() {
        return;
    }
    let site = Fixture::new();
    for text in ["[1]", "[1]", "{}", "broken"] {
        site.write("out/pull-requests.json", text);
        assert_eq!(site.publish("one"), 0);
        assert_eq!(site.served("pull-requests.json").is_some(), text == "{}");
    }
    assert_eq!(site.served("groups.json"), None);
    assert_eq!(site.alerts().len(), 2);
    assert!(site.alerts()[0].contains("pull-requests.json"));
}

#[test]
fn a_link_among_the_sources_refuses_the_release() {
    if !jail_starts() {
        return;
    }
    for source in [
        "groups.json",
        "out/pull-requests.json",
        "out/kg-export.json",
        "home/.local/state/plangraph/agents-view.json",
        "private/render-tree/ui/src/linked.js",
    ] {
        let site = Fixture::new();
        assert_eq!(site.publish("old"), 0);
        site.write("secret", r#"{"token":"x"}"#);
        symlink(site.path("secret"), site.path(source)).unwrap();
        assert_eq!(site.publish("new"), 1, "{source}");
        assert_eq!(site.served("plan.json").unwrap(), plan("old"), "{source}");
        assert!(site.alerts()[0].contains("link"), "{source}");
    }
}

#[test]
fn the_old_page_is_the_way_back_and_forth() {
    if !jail_starts() {
        return;
    }
    let mut site = Fixture::new();
    for main in ["new", "old", "new"] {
        site.env.insert("PLANGRAPH_WEB_MAIN".into(), main.into());
        assert_eq!(site.publish(main), 0);
        let page = site.served("index.html").unwrap();
        assert_eq!(site.served("plan.json").unwrap(), plan(main));
        if main == "new" {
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
            continue;
        }
        let mut expected: Vec<String> = GRAPH_LIBRARIES
            .iter()
            .flat_map(|library| [library.file, library.licence])
            .map(|name| format!("lib/{name}"))
            .collect();
        // A browser that still holds the interface asks for its bundle.
        expected.extend(["assets/index-main.js", "index.html", "plan.json"].map(str::to_owned));
        expected.sort();
        assert_eq!(site.release(), expected);
        for library in GRAPH_LIBRARIES {
            assert!(page.contains(&format!("lib/{}?v=", library.file)));
            assert!(!page.contains(library.url));
        }
    }
}

#[test]
fn two_publications_at_once_do_not_mix() {
    let mut site = Fixture::new();
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    let web = site.web();
    let cfg = &site.cfg;
    std::thread::scope(|scope| {
        for writer in ["a", "b"] {
            let (web, path) = (&web, site.path(&format!("{writer}.html")));
            scope.spawn(move || {
                for round in 0..6 {
                    fs::write(&path, rendered(&format!("{writer}{round}"))).unwrap();
                    assert_eq!(publish(cfg, web, &path, &|_| true), 0);
                }
            });
        }
    });
    let releases: Vec<_> = fs::read_dir(cfg.out.join("site/releases"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(releases.len(), 3);
    for release in releases {
        let plan = fs::read_to_string(release.join("plan.json")).unwrap();
        let page = fs::read_to_string(release.join("index.html")).unwrap();
        assert!(page.contains(&format!("{SNAPSHOT}{plan}</script>")));
    }
}

#[test]
fn the_plan_is_cut_from_the_element_the_renderer_writes() {
    let template = include_str!("../../../../src/plangraph/web/page_template.html");
    assert!(template.contains(&format!("{SNAPSHOT}@@SNAPSHOT_JSON@@</script>")));
}

#[test]
fn only_new_and_old_are_accepted_as_the_main_page() {
    let mut site = Fixture::new();
    for (value, old) in [("", false), ("new", false), ("old", true)] {
        site.env.insert("PLANGRAPH_WEB_MAIN".into(), value.into());
        assert_eq!(site.web().old, old);
    }
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "Old".into());
    assert!(Web::read(&site.env).is_err());
}

/// The example serves the folder at the root, as the live server does, and the old single file
/// while no release exists.
#[test]
fn the_nginx_example_serves_the_release_folder() {
    let config = include_str!("../../../../deploy/nginx/plan-page.conf.example");
    let block = |head: &str| {
        let rest = config.split_once(head).map(|parts| parts.1);
        let rest = rest.unwrap_or_else(|| panic!("no {head}"));
        rest.split_once('}').unwrap().0
    };
    let page = block("location / {");
    assert!(page.contains("alias /srv/plan/site/current/;"));
    assert!(page.contains("autoindex off;"));
    assert!(page.contains(r#"Cache-Control "private, no-cache""#));
    let assets = block("location ^~ /assets/ {");
    assert!(assets.contains("alias /srv/plan/site/current/assets/;"));
    assert!(assets.contains("immutable"));
    let start = block("location = / {");
    assert!(start.contains("root /srv/plan/site/current;"));
    assert!(start.contains("try_files /index.html @old;"));
    let old = block("location @old {");
    assert!(old.contains("try_files /plan-cdn.html =404;"));
    for served in [page, assets, start, old] {
        assert!(served.contains("auth_basic_user_file "));
    }
    assert!(!config.contains("plan-cdn.html;"));
    // Old links may carry their item in the query; a slash behind the old address changes nothing.
    for old in ["location = /plan {", "location = /plan/ {"] {
        assert!(block(old).contains("return 301 /$is_args$args;"), "{old}");
    }
}
