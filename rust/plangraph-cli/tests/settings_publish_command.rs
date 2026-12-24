//! `settings.json` as the built command makes and withdraws it.
#![cfg(target_os = "linux")]

use pg_page_check::GRAPH_LIBRARIES;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn put(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The built command with the variables of a publisher whose files all lie below `root`.
fn publisher(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command.env_clear().env("PATH", "/usr/bin:/bin");
    for (name, file) in [
        ("HOME", "home"),
        ("PLANGRAPH_OUT", "out"),
        ("PLANGRAPH_LIVE_TREE", "live"),
        ("PLANGRAPH_STATE", "private/state.json"),
        ("PLANGRAPH_GH_TOKEN_FILE", "token"),
        ("PLANGRAPH_SCRUB_WORDS", "words"),
    ] {
        command.env(name, root.join(file));
    }
    command
        .env("PLANGRAPH_REPO", "owner/repo")
        .env("PLANGRAPH_WEB_MAIN", "old");
    command
}

fn releases_with_settings(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root.join("out/site/releases"))
        .unwrap()
        .map(|release| release.unwrap().path().join("settings.json"))
        .filter(|file| file.exists())
        .collect()
}

#[test]
fn a_publication_that_fails_early_still_withdraws_settings_of_a_lost_word_list() {
    let tags = GRAPH_LIBRARIES.map(|library| library.cdn_tag()).join("");
    let page = format!(
        "<html><script type=\"application/json\" id=\"snapshot-data\">{{\"items\":[]}}</script>\
         {tags}<script>page</script></html>"
    );
    // The old page fails on an incomplete render; a bad release setting stops even earlier.
    for (staged, web_main, code) in [("<html>", "old", 1), (page.as_str(), "other", 2)] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for library in GRAPH_LIBRARIES {
            for (source, name) in library.files() {
                put(root, &format!("private/render-tree/{source}"), name);
            }
        }
        put(
            root,
            "private/render-tree/configuration/settings-page.toml",
            "schema = 1\nsource = []\n",
        );
        fs::create_dir_all(root.join("out")).unwrap();
        put(root, "words", "");
        put(root, "page.html", &page);
        let publish = |web_main: &str| {
            publisher(root)
                .env("PLANGRAPH_WEB_MAIN", web_main)
                .args(["live-page", "publish", "--page"])
                .arg(root.join("page.html"))
                .output()
                .unwrap()
        };
        let first = publish("old");
        assert!(first.status.success(), "{first:?}");
        assert_eq!(releases_with_settings(root).len(), 1, "{first:?}");
        fs::remove_file(root.join("words")).unwrap();
        put(root, "page.html", staged);
        let second = publish(web_main);
        assert_eq!(second.status.code(), Some(code), "{second:?}");
        assert_eq!(releases_with_settings(root), Vec::<PathBuf>::new());
    }
}

/// The registry holds limits outside its routes.
#[test]
fn the_export_of_this_repository_has_the_settings_of_every_part_of_the_registry() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    put(root, "words", "");
    let tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = publisher(root)
        .args(["settings-export", "--tree"])
        .arg(tree)
        .arg("--out")
        .arg(root.join("settings.json"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = fs::read(root.join("settings.json")).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&text).unwrap();
    let ids: Vec<&str> = document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    for id in [
        "routes.l3-implementer.legs",
        "host_admission.max_live_workers",
        "host_admission.by_platform.win32.commit_charge_max_pct",
        "policy.paid_local_cap_usd",
        "policy.review_counts.high.cross_family",
    ] {
        let id = format!("catalog/ai-registry.json#{id}");
        assert!(ids.contains(&id.as_str()), "no {id}");
    }
}
