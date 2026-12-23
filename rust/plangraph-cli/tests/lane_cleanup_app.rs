//! A real run against a hosted remote: it authenticates as the land App or does nothing, and the
//! token reaches the delete remote's Git calls only. The forge is a loopback stand-in; all Git
//! transport stays local.
#![cfg(unix)]

#[path = "lane_support/github_api.rs"]
mod github_api;
mod lane_support;
mod walk_support;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use github_api::{token_body, write_key, Api};
use lane_support::Fixture;
use std::{fs, path::PathBuf, process::Output};
use walk_support::walk;

const TOKEN: &str = "ghs_fixture_installation";

struct Hosted {
    f: Fixture,
    api: Api,
    host: String,
    key: PathBuf,
}

impl Hosted {
    fn new() -> Self {
        let f = Fixture::new();
        f.aged("topic/done", "main", "d.txt");
        f.lane("lane/done", "main", "l.txt", "l\n");
        f.merge_into_main(&["topic/done", "lane/done"]);
        f.hook_on(true);
        // Model a hosted remote at the URL query; record every Git call of the run.
        pg_worker_core::executable_test_support::write_script(
            &f.bin,
            "git",
            "#!/bin/sh\nprintf 'token=%s args=%s\\n' \"$PLANGRAPH_APP_TOKEN\" \"$*\" >> \"$FAKE_GH_DIR/git.log\"\nif [ \"$1\" = -C ] && [ \"$3 $4\" = 'remote get-url' ]; then\n  case \" $* \" in *' --push '*) cat \"$FAKE_GH_DIR/url-push\" ;; *) cat \"$FAKE_GH_DIR/url\" ;; esac\nelse\n  exec /usr/bin/git \"$@\"\nfi\n",
        );
        let api = Api::serve(|line, _| match line {
            "GET /api/v3/repos/fixture/origin/installation" => (200, r#"{"id":7}"#.into()),
            "POST /api/v3/app/installations/7/access_tokens" => (201, token_body(TOKEN, 3600)),
            _ => (404, "{}".into()),
        });
        let host = api.url.trim_start_matches("http://").to_string();
        let key = f.root.path().join(".config/plangraph/land-app.pem");
        let hosted = Self { f, api, host, key };
        hosted.urls(&hosted.url(""), &hosted.url(""));
        hosted.site("issuer = \"4711\"");
        hosted
    }

    fn url(&self, user: &str) -> String {
        format!("https://{user}{}/fixture/origin.git", self.host)
    }

    fn urls(&self, fetch: &str, push: &str) {
        self.f.set("url", &format!("{fetch}\n"));
        self.f.set("url-push", &format!("{push}\n"));
    }

    fn site(&self, land_app: &str) {
        self.f.site_config(&format!("[land_app]\n{land_app}\n"));
    }

    fn apply(&self) -> (Output, String) {
        let mut command = self.f.command(&[
            "lane-cleanup",
            "--repo",
            self.f.work.to_str().unwrap(),
            "--state",
            self.f.state.to_str().unwrap(),
            "--gh-host",
            &self.host,
            "--gh-repo",
            "fixture/origin",
            "--claims-reader",
            r#"env > "$FAKE_GH_DIR/claims-env"; cat "$FAKE_GH_DIR/claims.json""#,
            "--apply",
        ]);
        // The id of the landing status creator is another setting and never issues the token.
        command.env("PLANGRAPH_LAND_APP_ID", "999");
        let out = command.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out, text)
    }

    /// Exit 2 with `why`, every branch in place and no API call.
    fn refused(&self, why: &str) {
        let (out, text) = self.apply();
        assert_eq!(out.status.code(), Some(2), "{text}");
        assert!(text.contains(why), "{why}: {text}");
        let branches = self.f.branches();
        assert_eq!(branches, ["lane/done", "main", "topic/done"], "{text}");
        assert!(self.f.restore_text().is_empty(), "{text}");
        assert!(self.api.requests().is_empty(), "{text}");
    }
}

#[test]
fn without_the_issuer_or_key_a_real_run_names_them_and_does_nothing() {
    let hosted = Hosted::new();
    hosted.site("");
    hosted.refused("land_app.issuer");
    hosted.refused("land_app.key_file");
    hosted.site("issuer = \"4711\"");
    hosted.refused("is missing");
}

#[test]
fn a_token_is_never_asked_for_another_address_than_the_remotes() {
    let hosted = Hosted::new();
    write_key(&hosted.key, true);
    let user = format!("git{}", '@');
    for url in [
        format!("ssh://{user}{}/fixture/origin.git", hosted.host),
        hosted.url(&user),
    ] {
        hosted.urls(&url, &url);
        hosted.refused("must use https URLs");
    }
    // Two spellings of one repository are two addresses.
    hosted.urls(&hosted.url(""), hosted.url("").trim_end_matches(".git"));
    hosted.refused("must use https URLs");
    hosted.urls(&hosted.url(""), &hosted.url(""));
    let other = Api::serve(|_, _| (404, "{}".into()));
    hosted.site(&format!(
        "issuer = \"4711\"\napi_url = \"{}/api/v3\"",
        other.url
    ));
    hosted.refused("is not the API of the delete remote's host");
    assert!(other.requests().is_empty());
}

#[test]
fn every_remote_git_call_carries_the_token_and_nothing_else_does() {
    let hosted = Hosted::new();
    write_key(&hosted.key, true);
    let (out, text) = hosted.apply();
    assert!(out.status.success(), "{text}");
    assert_eq!(hosted.f.branches(), ["main"], "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    let calls = fs::read_to_string(hosted.f.gh.join("git.log")).unwrap();
    let parts: Vec<(&str, &str)> = calls
        .lines()
        .map(|c| c.split_once(" args=").expect(c))
        .collect();
    assert!(
        parts.iter().all(|(_, args)| !args.contains(TOKEN)),
        "{calls}"
    );
    let with_token = format!("token={TOKEN}");
    for (operation, at_least) in [
        (" fetch --no-recurse-submodules ", 1),
        (" ls-remote origin ", 3),
        (" push --recurse-submodules=no ", 2),
    ] {
        let remote: Vec<_> = parts
            .iter()
            .filter(|(_, args)| args.contains(operation))
            .collect();
        assert!(remote.len() >= at_least, "{operation}\n{calls}");
        assert!(
            remote.iter().all(|(token, _)| *token == with_token),
            "{operation}\n{calls}"
        );
    }
    let remote_call = |args: &str| {
        [" fetch --no", " ls-remote origin ", " push --recurse"]
            .iter()
            .any(|op| args.contains(op))
    };
    assert!(parts
        .iter()
        .all(|(token, args)| *token != with_token || remote_call(args)));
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
    let requests = hosted.api.requests();
    let lines: Vec<&str> = requests.iter().map(|r| r.line.as_str()).collect();
    assert_eq!(
        lines,
        [
            "GET /api/v3/repos/fixture/origin/installation",
            "POST /api/v3/app/installations/7/access_tokens"
        ]
    );
    let jwt = requests[0].authorization.trim_start_matches("Bearer ");
    let claims = URL_SAFE_NO_PAD
        .decode(jwt.split('.').nth(1).unwrap())
        .unwrap();
    let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
    assert_eq!(claims["iss"], 4711);
}
