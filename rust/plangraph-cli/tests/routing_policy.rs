#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::Value;

/// Exercise the legacy routing caller with the Rust policy built by this test.
fn caller(source: &str) -> Value {
    let output = test_python::command()
        .args(["-c", source])
        .env("PLANGRAPH_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn standalone_agy_has_sandboxed_tools_for_writers_and_researchers() {
    let result = caller(
        r#"
import json
from plangraph.routing_support.clients import build_standalone_fallback_command as command
print(json.dumps({role: command('agy', '', 'agy/gemini-4-hydrogen-high', role=role)
                  for role in ['implement', 'research', 'review']}))
"#,
    );
    for role in ["implement", "research"] {
        let argv = result[role].as_array().unwrap();
        assert!(
            argv.iter().any(|arg| arg == "--sandbox"),
            "{role}: {argv:?}"
        );
        assert!(argv
            .windows(2)
            .any(|pair| pair == ["--mode", "accept-edits"]));
        let settings = argv
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        let settings: Value = serde_json::from_str(settings[1].as_str().unwrap()).unwrap();
        assert_eq!(settings["toolPermission"], "proceed-in-sandbox");
        assert!(!argv
            .iter()
            .any(|arg| arg == "--dangerously-skip-permissions"));
    }
    let review = result["review"].as_array().unwrap();
    assert!(review.windows(2).any(|pair| pair == ["--mode", "plan"]));
    assert!(!review.iter().any(|arg| arg == "accept-edits"));
}

#[test]
fn agy_argv_unchanged_while_preparing_the_stdin_payload() {
    let result = caller(
        r#"
import json
from plangraph.routing_support.clients import build_standalone_fallback_command, launch_stdin_payload
rows = []
for is_nt, prompt in [(True, 'short'), (False, 'x' * 40000)]:
    argv = build_standalone_fallback_command('agy', prompt, 'test')
    before = list(argv)
    payload = launch_stdin_payload(argv, prompt, 'agy.exe', is_nt=is_nt)
    rows.append(dict(before=before, argv=argv, message_matches=json.loads(payload)['message']['content'] == prompt))
print(json.dumps(rows))
"#,
    );
    let expected = serde_json::json!([
        "agy",
        "--mode",
        "accept-edits",
        "--sandbox",
        "--settings",
        "{\"toolPermission\":\"proceed-in-sandbox\"}",
        "--model",
        "test",
        "-p",
        "",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json"
    ]);
    for row in result.as_array().unwrap() {
        assert_eq!(row["before"], expected);
        assert_eq!(row["argv"], row["before"]);
        assert_eq!(row["message_matches"], true);
    }
}

#[test]
fn required_review_pair_substitutes_for_every_unavailable_primary() {
    let result = caller(
        r#"
import json
from plangraph.planner.legs import DEFAULT_LEGS, REVIEW_MUSE, REVIEW_SUBQ, REVIEW_DEEPSEEK_GO
from plangraph.planner.seats import required_review_pair
legs = {leg.id: leg for leg in DEFAULT_LEGS}
def selected(ids, reason):
    _, seats, coverage = required_review_pair([legs[i] for i in ids],
        [] if reason is None else [{'leg': REVIEW_SUBQ, 'reason': reason}], {'gpt'})
    return [s.id for s in seats], coverage
print(json.dumps({
    'primary': selected([REVIEW_MUSE, REVIEW_SUBQ, REVIEW_DEEPSEEK_GO], None),
    'missing': [selected([REVIEW_MUSE, REVIEW_DEEPSEEK_GO], reason)
                for reason in [None, 'window_class', 'benchmark_unmeasured', 'review_route_excluded', 'quota']],
    'unfilled': selected([REVIEW_DEEPSEEK_GO], 'window_class'),
}))
"#,
    );
    assert_eq!(
        result["primary"][0],
        serde_json::json!(["opencode-go-muse-ember", "opencode-go-subq-savant"])
    );
    for alternative in result["missing"].as_array().unwrap() {
        assert_eq!(
            alternative[0],
            serde_json::json!(["opencode-go-muse-ember", "opencode-go-deepseek-v4-flash"])
        );
        assert_eq!(alternative[1][1]["covers"], serde_json::json!(["gpt"]));
    }
    assert_eq!(
        result["unfilled"][0],
        serde_json::json!(["opencode-go-deepseek-v4-flash"])
    );
}
