use pg_worker_core::run::record::{new_run_id, run_dir, valid_run_id};
use serde_json::Value;
use std::path::Path;

/// The start of the name of a review ticket in a native writer's run folder.
const TICKET: &str = "review-ticket-";

/// The native driver's proof that it started a review of `head`: a file in its own run folder.
/// Returns the file name, which the review card carries.
pub(crate) fn issue_ticket(folder: &Path, head: &str) -> std::io::Result<String> {
    let name = format!("{TICKET}{}", new_run_id());
    std::fs::write(folder.join(&name), head)?;
    Ok(name)
}

/// Whether the card names a ticket for `head` in the run folder of a live native writer of this
/// state. A card is caller input, so its `native_writer_run` text alone proves nothing.
pub(crate) fn driver_started(state: &Path, card: &Value, head: &str) -> bool {
    let (Some(run), Some(ticket)) = (
        card["native_writer_run"]
            .as_str()
            .or_else(|| card["native_review_driver"].as_str()),
        card["native_review_ticket"].as_str(),
    ) else {
        return false;
    };
    let Ok(folder) = run_dir(state, run) else {
        return false;
    };
    ticket.strip_prefix(TICKET).is_some_and(valid_run_id)
        && crate::records::read_record_file(&folder.join("record.json")).is_ok_and(|record| {
            record["run_kind"] == "native-codex"
                && matches!(record["status"].as_str(), Some("running" | "waiting"))
                && record["ended"].is_null()
        })
        && std::fs::read_to_string(folder.join(ticket)).is_ok_and(|named| named == head)
}

/// Return the last standalone test report, ignoring Markdown examples.
pub(crate) fn tests_line(text: &str) -> Option<&str> {
    test_report(text).map(|(_, body)| body)
}

/// The report that says no test ran, or `None` when the answer reports a test run.
pub(crate) fn gap(text: &str) -> Option<&str> {
    reported(text).is_none().then(|| {
        tests_line(text)
            .filter(|line| !line.is_empty())
            .unwrap_or("none: reviewer supplied no test result")
    })
}

pub(crate) fn required(leg: &serde_json::Value) -> bool {
    use crate::cli_review::{eligible, DIRECT_SONNET_MODEL, SONNET_HIGH_MODEL};
    matches!(
        leg["id"].as_str(),
        Some(SONNET_HIGH_MODEL | "agy-claude-sonnet-5-5-high")
    ) || ((leg["model"] == SONNET_HIGH_MODEL || leg["model"] == DIRECT_SONNET_MODEL)
        && eligible(leg))
}

fn test_report(text: &str) -> Option<(std::ops::Range<usize>, &str)> {
    let mut fence: Option<(u8, usize)> = None;
    let mut report = None;
    let mut offset = 0;
    for segment in text.split_inclusive('\n') {
        let start = offset;
        offset += segment.len();
        let raw = segment.trim_end_matches(['\r', '\n']);
        let line = raw.trim_start_matches(' ');
        if raw.len() - line.len() >= 4 || line.starts_with('\t') {
            continue;
        }
        if let Some(marker @ (b'`' | b'~')) = line.bytes().next() {
            let width = line.bytes().take_while(|&byte| byte == marker).count();
            if let Some((open, minimum)) = fence {
                if marker == open && width >= minimum && line[width..].trim().is_empty() {
                    fence = None;
                }
            } else if width >= 3 {
                fence = Some((marker, width));
            }
            continue;
        }
        if fence.is_none() {
            if let Some(body) = line.strip_prefix("TESTS:") {
                report = Some((start..start + raw.len(), body.trim()));
            }
        }
    }
    report
}

pub(crate) fn set_tests_line(mut text: String, line: &str) -> String {
    if let Some((range, _)) = test_report(&text) {
        text.replace_range(range, line);
    } else {
        text.insert_str(0, &format!("{line}\n"));
    }
    text
}

pub(crate) fn reported(text: &str) -> Option<&str> {
    tests_line(text).filter(|report| {
        let lower = report.to_ascii_lowercase();
        if lower.contains("requires approval")
            || lower.contains("not permitted")
            || lower
                .split(|c: char| !c.is_ascii_alphabetic())
                .any(|word| matches!(word, "denied" | "disallowed"))
        {
            return false;
        }
        let mut words = report
            .split(|c: char| c == ':' || c.is_whitespace())
            .filter(|word| !word.is_empty());
        let mut first = words.next().map(str::to_ascii_lowercase);
        if matches!(first.as_deref(), Some("i" | "we")) {
            first = words.next().map(str::to_ascii_lowercase);
        }
        if matches!(first.as_deref(), Some("can" | "could" | "did"))
            && words
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("not"))
        {
            return false;
        }
        first.is_some_and(|word| {
            !matches!(
                word.as_str(),
                "none"
                    | "no"
                    | "not"
                    | "couldn't"
                    | "couldn’t"
                    | "cannot"
                    | "can't"
                    | "can’t"
                    | "didn't"
                    | "didn’t"
                    | "unable"
                    | "unavailable"
                    | "skipped"
                    | "untested"
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{reported, required};
    use serde_json::json;

    /// Exercise the verdict poster for stored and current Sonnet model names.
    #[test]
    fn the_verdict_poster_requires_tests_for_both_sonnet_versions() {
        let state = tempfile::tempdir().unwrap();
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/seat_verdict.py");
        for model in ["claude-sonnet-5-5", "claude-sonnet-5-6"] {
            let evidence = json!({
                "requested_model":model,"served_model":model,"finish_reason":"stop",
                "verdict":"pass","test_gaming":"no","correlation_id":"fixture",
                "prompt_sha256":"ab".repeat(32),"head_sha":"a".repeat(40),"run_id":"run-example"
            });
            std::fs::write(state.path().join("evidence.json"), evidence.to_string()).unwrap();
            std::fs::write(state.path().join("record.json"), "{}").unwrap();
            for (answer, code) in [
                ("VERDICT: PASS\n", 4),
                (
                    "TESTS: cargo test -p fixture — 1 passed\nVERDICT: PASS\n",
                    0,
                ),
            ] {
                std::fs::write(state.path().join("review.txt"), answer).unwrap();
                let output = crate::test_python::command()
                    .arg(&script)
                    .args([
                        "--dry-run",
                        "--key",
                        "demo:A",
                        "--writer-family",
                        "meta",
                        "--seat-dir",
                    ])
                    .arg(state.path())
                    .arg("--token-dir")
                    .arg(state.path())
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(code), "{model}: {output:?}");
                if code == 4 {
                    assert!(String::from_utf8_lossy(&output.stderr)
                        .contains("Sonnet review tests unavailable"));
                }
            }
        }
    }

    #[test]
    fn both_sonnet_seats_require_test_evidence() {
        for (id, harness) in [
            ("agy-claude-sonnet-5-5-high", "agy"),
            ("claude-sonnet-5-5-high", "claude"),
        ] {
            assert!(required(&json!({"id":id})), "{id}");
            assert!(
                required(&json!({"harness":harness,"model":"claude-sonnet-5-5-high"})),
                "{harness}"
            );
        }
        assert!(required(
            &json!({"harness":"claude","model":"claude-sonnet-5-6"})
        ));
        assert!(!required(
            &json!({"harness":"agy","model":"gemini-4-hydrogen-high"})
        ));
    }

    #[test]
    fn only_a_standalone_nonempty_tests_line_reports_tests() {
        for text in [
            "VERDICT: ACCEPT\n",
            "TESTS: none: Bash denied\n",
            "TESTS: pytest -q tests/test_fixture.py — permission denied\n",
            "TESTS: cargo test -p fixture (requires approval)\n",
            "TESTS: NONE\n",
            "TESTS: not run (denied)\n",
            "TESTS: could not run any tests\n",
            "TESTS: I couldn't run any tests (Bash requires approval)\n",
            "TESTS: We did not run pytest\n",
            "TESTS: Unable to run pytest\n",
            "TESTS: no tests executed\n",
            "TESTS: Cannot run Cargo tests\n",
            "TESTS:   \n",
            "> TESTS: pytest fixture.py — passed\n",
            "```text\nTESTS: cargo test -p fixture — passed\n```\n",
            "~~~~text\n~~~\nTESTS: cargo test -p fixture — passed\n~~~~\n",
            "    TESTS: pytest fixture.py — passed\n",
            "TESTS: pytest fixture.py — passed\nTESTS: none: denied\n",
        ] {
            assert_eq!(reported(text), None, "{text}");
        }
        assert_eq!(
            reported(
                "FILES READ: lib.rs\nTESTS: cargo test -p fixture — 1 passed\nVERDICT: ACCEPT"
            ),
            Some("cargo test -p fixture — 1 passed")
        );
        assert_eq!(
            reported("TESTS: I ran pytest fixture.py — 1 failed"),
            Some("I ran pytest fixture.py — 1 failed")
        );
    }
}
