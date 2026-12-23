//! The fixture's two-item repository and the gated route, launch and reviewer adapters.
use super::{ITEMS, PRIMARY, SPARE};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Commit one path per item, each under its own trailer, and stamp the head for the CLI seat.
pub(super) fn commits(repo: &Path) -> (String, String) {
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(
        repo.join(".gitignore"),
        include_str!("../../../../.gitignore"),
    )
    .unwrap();
    git(&["add", ".gitignore"]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    for (item, path) in ITEMS {
        fs::write(repo.join(path), "fn fixture() {}\n").unwrap();
        git(&["add", path]);
        git(&[
            "commit",
            "-qm",
            &format!("Fixture\n\nPlan-Item: {item}\nWriter: gpt-5"),
        ]);
    }
    git(&["checkout", "-q", "--detach"]);
    let head = git(&["rev-parse", "HEAD"]);
    fs::create_dir(repo.join(".git/fast-checks")).unwrap();
    fs::write(repo.join(".git/fast-checks").join(&head), "green\n").unwrap();
    (base, head)
}

/// Write the adapters. Every seat waits for its family's gate file, which names its answer.
pub(super) fn adapters(root: &Path, repo: &Path, head: &str, gateway: &str) -> (PathBuf, PathBuf) {
    let legs = json!([
        {"id":PRIMARY,"family":"anthropic","model":"claude-sonnet-5-6","harness":"claude",
         "tool_mode":"tools","reasoning_effort":"high"},
        {"id":SPARE,"family":"deepseek","model":"opencode-go/deepseek-v4-flash",
         "harness":"opencode","tool_mode":"tools"},
    ]);
    let route = root.join("route");
    let plan = json!({"first_leg":legs[0],"legs":legs,
        "seat_admission":{"legs":{PRIMARY:4,SPARE:4}}});
    write_private_executable(&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));
    let program = root.join("reviewer");
    // Only the seat that reviews `one.rs` alone turns `finding` into a dissent.
    write_private_executable(
        &program,
        r#"#!/bin/sh
input=$(cat)
tries=0
while [ ! -f "$GATE" ] && [ "$tries" -lt 1200 ]; do sleep 0.05; tries=$((tries + 1)); done
answer=$(cat "$GATE")
case "$input" in *"(paths: one.rs)"*) ;; *) [ "$answer" = finding ] && answer=pass ;; esac
case "$answer" in
  pass) printf '%s\n' "$INIT" "$PASS" ;;
  finding) printf '%s\n' "$INIT" "$FINDING" ;;
  *) exit 1 ;;
esac
"#,
    );
    let frame = |verdict: &str| {
        let answer =
            format!("FILES READ: one.rs, two.rs\nHEAD: {head}\n{verdict}\nTEST_GAMING: no\n");
        json!({"type":"result","subtype":"success","is_error":false,"result":answer}).to_string()
    };
    let (pass, finding) = (
        frame("VERDICT: PASS"),
        frame("FINDING: HIGH one.rs:1 - fixture dissent\nVERDICT: REQUEST_CHANGES"),
    );
    let provider =
        json!({"provider":{"opencode-go":{"options":{"baseURL":format!("{gateway}/v1")}}}});
    let init = json!({"type":"system","subtype":"init","model":"claude-sonnet-5-6"}).to_string();
    let spec = |family: &str, extra: &[&str], finding: &str, key: &str, value: String| {
        let mut argv = vec![json!(program)];
        argv.extend(extra.iter().map(|arg| json!(arg)));
        let mut env =
            json!({"GATE":root.join(format!("{family}.go")),"PASS":pass,"FINDING":finding});
        env[key] = json!(value);
        let spec = json!({"argv":argv,"cwd":repo,"env":env,"prompt":"review","stdin":"review"});
        fs::write(root.join(format!("{family}.json")), spec.to_string()).unwrap();
    };
    let claude = [
        "--model",
        "claude-sonnet-5-6",
        "--tools",
        "Read",
        "--allowedTools",
        "Read",
        "--disallowedTools",
        "Write",
    ];
    spec("primary", &claude, &finding, "INIT", init);
    let opencode = ["--model", "opencode-go/deepseek-v4-flash"];
    let other = frame("FINDING: HIGH one.rs:1 - spare dissent\nVERDICT: REQUEST_CHANGES");
    spec(
        "spare",
        &opencode,
        &other,
        "OPENCODE_CONFIG_CONTENT",
        provider.to_string(),
    );
    let launch = root.join("launch");
    write_private_executable(
        &launch,
        format!(
            "#!/bin/sh\ncase \"$(cat)\" in *{SPARE}*) family=spare ;; *) family=primary ;; esac\ncat '{}'/\"$family\".json\n",
            root.display()
        ),
    );
    (route, launch)
}
