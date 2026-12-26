//! `settings.json` as the built command makes and withdraws it.
#![cfg(target_os = "linux")]

use pg_page_check::GRAPH_LIBRARIES;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

/// Publish a release with settings, then let the caller interrupt the next publication.
fn first_release(root: &Path) {
    let tags = GRAPH_LIBRARIES.map(|library| library.cdn_tag()).join("");
    let page = format!(
        "<html><script type=\"application/json\" id=\"snapshot-data\">{{\"items\":[]}}</script>\
         {tags}<script>page</script></html>"
    );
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
    let first = publish_page(root, "old").output().unwrap();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(releases_with_settings(root).len(), 1, "{first:?}");
}

/// Run the same staged page through the old page and release publication.
fn publish_page(root: &Path, web_main: &str) -> Command {
    let mut command = publisher(root);
    command
        .env("PLANGRAPH_WEB_MAIN", web_main)
        .args(["live-page", "publish", "--page"])
        .arg(root.join("page.html"));
    command
}

/// Even a failure before the release step must withdraw previously published settings.
#[test]
fn a_publication_that_fails_early_still_withdraws_settings_of_a_lost_word_list() {
    // The old page fails on an incomplete render; a bad release setting stops even earlier.
    for (web_main, code) in [("old", 1), ("other", 2)] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        first_release(root);
        fs::remove_file(root.join("words")).unwrap();
        if web_main == "old" {
            put(root, "page.html", "<html>");
        }
        let second = publish_page(root, web_main).output().unwrap();
        assert_eq!(second.status.code(), Some(code), "{second:?}");
        assert_eq!(releases_with_settings(root), Vec::<PathBuf>::new());
    }
}

/// Lose the list after the publisher opens the staged page but before it rejects the render.
#[test]
fn a_failed_render_withdraws_settings_when_words_were_lost_during_the_read() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    first_release(root);
    let page = root.join("page.html");
    fs::remove_file(&page).unwrap();
    assert!(Command::new("mkfifo")
        .arg(&page)
        .status()
        .unwrap()
        .success());
    let child = publish_page(root, "old")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Opening the write end waits for the staged-page reader, which runs after initial withdrawal.
    let mut render = fs::OpenOptions::new().write(true).open(&page).unwrap();
    fs::remove_file(root.join("words")).unwrap();
    render.write_all(b"<html>").unwrap();
    drop(render);
    let second = child.wait_with_output().unwrap();
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("rendered page is empty or incomplete")
    );
    assert_eq!(releases_with_settings(root), Vec::<PathBuf>::new());
}

/// Export the configured public repository names from an installed registry.
#[test]
fn the_export_names_the_public_repositories_in_the_installed_host_registry() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    put(
        root,
        "home/.config/plangraph/hosts.json",
        include_str!("../../../docs/schemas/examples/hosts.example.json"),
    );
    let document = export_repository(root);
    let row = document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "hosts.json#public_repos")
        .expect("the installed registry has public_repos");
    assert_eq!(row["value"], "plangraph", "{row}");
}

/// The registry holds limits outside its routes.
#[test]
fn the_export_of_this_repository_has_the_settings_of_every_part_of_the_registry() {
    let root = tempfile::tempdir().unwrap();
    let document = export_repository(root.path());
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

/// Export this checkout with the installed files of the temporary publisher.
fn export_repository(root: &Path) -> serde_json::Value {
    put(root, "words", "");
    let tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = root.join("settings.json");
    let output = publisher(root)
        .args(["settings-export", "--tree"])
        .arg(tree)
        .arg("--out")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
