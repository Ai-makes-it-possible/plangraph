//! A real run against a hosted remote: it authenticates as the land App or does nothing, and the
//! token reaches Git only. The API is a loopback stand-in; all Git transport stays local.
#![cfg(unix)]

#[path = "lane_support/github_api.rs"]
mod github_api;
mod lane_support;
use github_api::{token_body, write_key, Api};
use lane_support::Fixture;
use std::{fs, path::PathBuf, process::Output};

const TOKEN: &str = "ghs_fixture_installation";

struct Hosted {
    f: Fixture,
    api: Api,
    key: PathBuf,
}

impl Hosted {
    fn new(url: &str) -> Self {
        let f = Fixture::new();
        f.aged("topic/done", "main", "d.txt");
        f.lane("lane/done", "main", "l.txt", "l\n");
        f.merge_into_main(&["topic/done", "lane/done"]);
        f.set_history("topic/done", &[]);
        f.hook_on(true);
        // Model a hosted remote at the URL query; record every Git call of the run.
        pg_worker_core::executable_test_support::write_script(
            &f.bin,
            "git",
            "#!/bin/sh\nprintf 'token=%s args=%s\\n' \"${PLANGRAPH_APP_TOKEN:+set}\" \"$*\" >> \"$FAKE_GH_DIR/git.log\"\nif [ \"$1\" = -C ] && [ \"$3 $4\" = 'remote get-url' ]; then\n  cat \"$FAKE_GH_DIR/url\"\nelse\n  exec /usr/bin/git \"$@\"\nfi\n",
        );
        f.set("url", &format!("{url}\n"));
        let api = Api::serve(|line, _| match line {
            "GET /repos/fixture/origin/installation" => (200, r#"{"id":7}"#.into()),
            "POST /app/installations/7/access_tokens" => (201, token_body(TOKEN, 3600)),
            _ => (404, "{}".into()),
        });
        f.site_config(&format!("[land_app]\napi_url = \"{}\"\n", api.url));
        let key = f.root.path().join(".config/plangraph/land-app.pem");
        Self { f, api, key }
    }

    fn apply(&self, app_id: Option<&str>) -> (Output, String) {
        let reader = format!(
            "env > {}; cat {}",
            self.f.gh.join("claims-env").display(),
            self.f.gh.join("claims.json").display()
        );
        let mut command = self.f.command(&[
            "lane-cleanup",
            "--repo",
            self.f.work.to_str().unwrap(),
            "--state",
            self.f.state.to_str().unwrap(),
            "--gh-host",
            "forge.invalid",
            "--gh-repo",
            "fixture/origin",
            "--claims-reader",
            &reader,
            "--apply",
        ]);
        if let Some(id) = app_id {
            command.env("PLANGRAPH_LAND_APP_ID", id);
        }
        let out = command.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out, text)
    }

    fn untouched(&self, text: &str) {
        let branches = self.f.branches();
        assert_eq!(branches, ["lane/done", "main", "topic/done"], "{text}");
        assert!(self.f.restore_text().is_empty(), "{text}");
    }
}

const HTTPS: &str = "https://forge.invalid/fixture/origin.git";

#[test]
fn without_the_app_id_or_key_a_real_run_names_them_and_does_nothing() {
    let hosted = Hosted::new(HTTPS);
    let (out, text) = hosted.apply(None);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("PLANGRAPH_LAND_APP_ID"), "{text}");
    assert!(text.contains("land_app.key_file"), "{text}");
    hosted.untouched(&text);
    let (out, text) = hosted.apply(Some("4711"));
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("is missing"), "{text}");
    hosted.untouched(&text);
    assert!(hosted.api.requests().is_empty());
}

#[test]
fn a_remote_that_cannot_use_the_token_is_refused() {
    let user = format!("git{}", '@');
    for url in [
        format!("{user}forge.invalid:fixture/origin"),
        format!("https://{user}forge.invalid/fixture/origin"),
    ] {
        let hosted = Hosted::new(&url);
        write_key(&hosted.key, true);
        let (out, text) = hosted.apply(Some("4711"));
        assert_eq!(out.status.code(), Some(2), "{text}");
        assert!(text.contains("must use https URLs"), "{text}");
        hosted.untouched(&text);
        assert!(hosted.api.requests().is_empty());
    }
}

#[test]
fn the_token_reaches_git_only() {
    let hosted = Hosted::new(HTTPS);
    write_key(&hosted.key, true);
    let (out, text) = hosted.apply(Some("4711"));
    assert!(out.status.success(), "{text}");
    assert_eq!(hosted.f.branches(), ["main"], "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    let calls = fs::read_to_string(hosted.f.gh.join("git.log")).unwrap();
    assert!(!calls.contains(TOKEN), "{calls}");
    for operation in ["fetch --prune", "ls-remote origin", "push --quiet"] {
        assert!(
            calls
                .lines()
                .any(|c| c.starts_with("token=set") && c.contains(operation)),
            "{operation}\n{calls}"
        );
    }
    assert!(!calls
        .lines()
        .any(|c| c.starts_with("token=set") && c.contains("worktree list")));
    let claims = fs::read_to_string(hosted.f.gh.join("claims-env")).unwrap();
    assert!(!claims.contains(TOKEN) && !claims.contains("PLANGRAPH_APP_TOKEN"));
    assert!(!hosted.f.gh.join("token-leaks").exists());
    for entry in walk(&hosted.f.state) {
        let bytes = fs::read(&entry).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(TOKEN),
            "{entry:?}"
        );
    }
    let lines: Vec<String> = hosted.api.requests().into_iter().map(|r| r.line).collect();
    assert_eq!(
        lines,
        [
            "GET /repos/fixture/origin/installation",
            "POST /app/installations/7/access_tokens"
        ]
    );
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| {
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
