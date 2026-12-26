use pg_worker_core::run::record::{new_run_id, run_dir, valid_run_id};
use serde_json::{json, Value};
use std::path::Path;

/// The start of the name of a review ticket in a native writer's run folder.
const TICKET: &str = "review-ticket-";

/// The native driver's proof that it started a review of `head`: a file in its own run folder.
/// Returns the file name, which the review card carries.
pub(crate) fn issue_ticket(folder: &Path, head: &str) -> std::io::Result<String> {
    let name = format!("{TICKET}{}", new_run_id());
    pg_worker_core::run::record_io::atomic_write_private(&folder.join(&name), head.as_bytes())?;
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

/// Validate a ticket locally or ask the registered computer that issued it.
pub(crate) fn driver_started_on_owner(state: &Path, card: &Value, head: &str) -> bool {
    driver_started_on_owner_with(
        state,
        card,
        head,
        crate::worker_liveness::registry,
        crate::worker_liveness::remote,
    )
}

/// Resolve the owner and bind the transport response to all four request fields.
fn driver_started_on_owner_with(
    state: &Path,
    card: &Value,
    head: &str,
    registry: impl FnOnce() -> Result<pg_worker_core::hosts::HostRegistry, String>,
    remote: impl FnOnce(&pg_worker_core::hosts::HostEntry) -> Result<std::process::Command, String>,
) -> bool {
    if driver_started(state, card, head) {
        return true;
    }
    let (Some(owner), Some(run), Some(ticket)) = (
        card["native_review_owner"].as_str(),
        card["native_writer_run"]
            .as_str()
            .or_else(|| card["native_review_driver"].as_str()),
        card["native_review_ticket"].as_str(),
    ) else {
        return false;
    };
    if !valid_run_id(run)
        || !ticket.strip_prefix(TICKET).is_some_and(valid_run_id)
        || !pg_worker_core::lane_delete::valid_sha(head)
    {
        return false;
    }
    let Ok(registry) = registry() else {
        return false;
    };
    let Some(host) = registry
        .resolve(owner)
        .filter(|host| host.id != registry.self_host().id)
    else {
        return false;
    };
    if !host
        .id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return false;
    }
    let Ok(mut command) = remote(host) else {
        return false;
    };
    command.args([
        "pg-spawnd",
        "review-ticket-owner",
        host.id.as_str(),
        run,
        ticket,
        head,
    ]);
    crate::adapter::run_command(command, std::time::Duration::from_secs(10)).is_ok_and(
        |(code, bytes, _)| {
            code == 0
                && serde_json::from_slice::<Value>(&bytes).is_ok_and(|reply| {
                    reply == json!({"owner":host.id,"run_id":run,"ticket":ticket,"head":head})
                })
        },
    )
}

/// Verify an exact ticket against this computer's live, locally owned writer.
pub(crate) fn owner(args: &[String], out: &mut dyn std::io::Write) -> Result<(), String> {
    let [owner, run, ticket, head] = args else {
        return Err("review-ticket-owner needs the owner, run, ticket and head".into());
    };
    let registry = crate::worker_liveness::registry()?;
    let host = registry.self_host();
    if &host.id != owner || !pg_worker_core::lane_delete::valid_sha(head) {
        return Err("review ticket reached a different owner or has an invalid head".into());
    }
    let state = if host.state_dir.is_empty() {
        crate::state::resolve_state(None, |key| std::env::var_os(key))?
    } else {
        host.state_dir.clone().into()
    };
    let writer = crate::records::read_local_record(&state, run)
        .map_err(|_| "review ticket writer unavailable")?;
    if pg_worker_core::run::review_signal::is_origin_copy(&writer)
        || writer["host"]
            .as_str()
            .and_then(|name| registry.resolve(name))
            .map(|host| &host.id)
            != Some(owner)
        || !driver_started(
            &state,
            &json!({"native_writer_run":run,"native_review_ticket":ticket}),
            head,
        )
    {
        return Err("review ticket did not match an owner record".into());
    }
    writeln!(
        out,
        "{}",
        json!({"owner":owner,"run_id":run,"ticket":ticket,"head":head})
    )
    .map_err(|error| error.to_string())
}

/// Admit a local comparison only against its owner's exact checked writer head.
pub(crate) fn admit_local_scope(
    state: &Path,
    card: &Value,
) -> Result<(), crate::errors::ToolError> {
    use crate::{cli_review::git, placement::parameter};
    let refuse = || parameter("native comparison does not match the owner's checked head");
    let diff = &card["diff_ref"];
    let (Some(run), Some(repo), Some(base), Some(head), Some(exact)) = (
        card["native_writer_run"].as_str(),
        diff["repo"].as_str(),
        diff["base"].as_str(),
        diff["head"].as_str(),
        card["native_review_exact_head"].as_str(),
    ) else {
        return Err(refuse());
    };
    if ![base, head, exact]
        .into_iter()
        .all(pg_worker_core::lane_delete::valid_sha)
        || !driver_started(state, card, head)
    {
        return Err(refuse());
    }
    let dir = run_dir(state, run).map_err(|_| refuse())?;
    let writer = crate::records::read_record_file(&dir.join("record.json"))?;
    let basis = &writer["review_base"];
    let repo = Path::new(repo);
    if writer["base_admitted"] != true
        || writer["run_id"] != run
        || writer["role"] != "implement"
        || writer["overflow_remote"] == true
        || writer["origin_receipt"] == true
        || writer["final_head"] != exact
        || basis["head"] != exact
        || writer["repo"].as_str().map(Path::new) != Some(repo)
        || !["review_ready", "fast_checks"].into_iter().any(|field| {
            let checks = &writer[field];
            checks["head"] == exact
                && checks["status"] == "passed"
                && checks["review_base"] == *basis
        })
    {
        return Err(refuse());
    }
    let main = basis["observed_main"]
        .as_str()
        .filter(|sha| pg_worker_core::lane_delete::valid_sha(sha))
        .ok_or_else(refuse)?;
    if git(repo, &["rev-parse", "--verify", "refs/remotes/origin/main"])? != main {
        return Err(parameter("base_stale: native review upstream changed"));
    }
    git(repo, &["merge-base", "--is-ancestor", base, head])?;
    git(repo, &["merge-base", "--is-ancestor", head, exact])?;
    Ok(())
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

    /// A remote reply cannot waive tests for a different owner, run, ticket or head.
    #[cfg(unix)]
    #[test]
    fn remote_review_ticket_requires_the_exact_owner_reply() {
        let state = tempfile::tempdir().unwrap();
        let head = "a".repeat(40);
        let card = json!({"native_writer_run":"run-writer", "native_review_ticket":"review-ticket-run-issued",
            "native_review_owner":"fixture-owner"});
        let host = |id, transport, ssh| {
            json!({
                "id":id, "aliases":[], "transport":transport, "ssh_target":ssh,
                "os":"linux", "state_dir":state.path(),
                "caps":{"max_runs":4,"max_writers":2,"max_seats":2,"max_sessions":5,"mem_floor_mb":1024},
                "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"roles":[],"repos":{}
            })
        };
        let registry = || {
            Ok(pg_worker_core::hosts::HostRegistry::from_json_str(&json!({
            "version":1, "self":"fixture-reader", "hosts":[host("fixture-reader", "local", None),
                host("fixture-owner", "ssh", Some("fixture-owner"))]
        }).to_string()).unwrap())
        };
        for mismatch in [
            None,
            Some("owner"),
            Some("run_id"),
            Some("ticket"),
            Some("head"),
        ] {
            let verifies = super::driver_started_on_owner_with(
                state.path(),
                &card,
                &head,
                registry,
                |host| {
                    assert_eq!(host.id, "fixture-owner");
                    let mut reply = json!({"owner":host.id, "run_id":"run-writer", "ticket":"review-ticket-run-issued", "head":head});
                    if let Some(field) = mismatch {
                        reply[field] = json!("different");
                    }
                    let mut command = std::process::Command::new("/bin/sh");
                    command.args(["-c", "test \"$2 $3 $4 $5 $6 $7\" = \"pg-spawnd review-ticket-owner fixture-owner run-writer review-ticket-run-issued $HEAD_SHA\" && printf '%s' \"$1\"", "fixture", &reply.to_string()]);
                    command.env("HEAD_SHA", &head);
                    Ok(command)
                },
            );
            assert_eq!(verifies, mismatch.is_none(), "{mismatch:?}");
        }
    }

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
