//! Exercise the stored-review rule across actual harness and reroute record shapes.
use super::*;
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Counts,
    High,
    Refusal,
    NoEvidence,
}

/// All readers receive the same result for the same saved answer copies.
#[test]
fn stored_review_rule_across_answer_copies_and_harnesses() {
    use Effect::*;
    const HEAD: &str = "head";
    const FAMILY: &str = "anthropic";
    const PASS: &str = "FILES READ: src/lib.rs\nTEST-GAMING: no\nVERDICT: ACCEPT";
    const HIGH: &str = "HIGH: missing check";
    let make = |harness, tail: Value, rendered: Value, attempts| {
        json!({"role":"review","head_sha":HEAD,"served_family":FAMILY,"served_model":"fixture-model",
            "status":"completed","exit_code":0,"chosen_leg":{"harness":harness},
            "stdout_tail":tail,"rendered_review_answer":rendered,"attempts":attempts})
    };
    let attempt = |tail: Value| json!({"status":"completed","served_family":FAMILY,"served_model":"fixture-model","stdout_tail":tail});
    let rerouted =
        |tail: Value| json!([{"status":"limited","stdout_tail":"HTTP 429\n"}, attempt(tail)]);
    let full = json!(PASS);
    let silent = Value::Null;
    let bad = json!({"invalid":true});
    let high = json!(HIGH);
    let codex = format!(
        "{}\n{}\n",
        json!({"type":"item.completed","item":{"type":"agent_message","text":PASS}}),
        json!({"type":"turn.completed"})
    );
    let claude =
        json!({"type":"result","subtype":"success","is_error":false,"result":PASS}).to_string();
    let muse = json!({"payload_type":"run.terminal.completed","payload":{"terminal":"completed","text":PASS}}).to_string();
    let opencode = format!(
        "{}\n{}\n",
        json!({"type":"text","part":{"text":PASS}}),
        json!({"type":"step_finish","part":{"reason":"stop"}})
    );
    let mut cases = vec![
        (
            "legacy run answer",
            make("claude", full.clone(), silent.clone(), json!([{}])),
            Counts,
        ),
        (
            "one serving answer",
            make(
                "claude",
                silent.clone(),
                silent.clone(),
                json!([attempt(full.clone())]),
            ),
            NoEvidence,
        ),
        (
            "rerouted, aggregate agrees",
            make(
                "claude",
                json!(format!("HTTP 429\n{PASS}")),
                full.clone(),
                rerouted(full.clone()),
            ),
            Counts,
        ),
        (
            "rerouted, no serving answer",
            make(
                "claude",
                full.clone(),
                full.clone(),
                rerouted(silent.clone()),
            ),
            NoEvidence,
        ),
        (
            "rerouted, absent answer with dissent",
            make(
                "claude",
                high.clone(),
                full.clone(),
                rerouted(silent.clone()),
            ),
            High,
        ),
        (
            "contrary verdict without dissent",
            make(
                "claude",
                json!("VERDICT: FIX"),
                full.clone(),
                silent.clone(),
            ),
            NoEvidence,
        ),
        (
            "unreadable without dissent",
            make("claude", bad.clone(), full.clone(), silent.clone()),
            NoEvidence,
        ),
        (
            "unreadable cannot hide a HIGH",
            make("claude", bad, high.clone(), silent.clone()),
            High,
        ),
        (
            "empty copy",
            make("claude", json!(""), full.clone(), silent.clone()),
            NoEvidence,
        ),
        (
            "no verdict",
            make(
                "claude",
                json!("FILES READ: src/lib.rs"),
                silent.clone(),
                silent.clone(),
            ),
            NoEvidence,
        ),
        (
            "early refusal before a passing footer",
            make(
                "claude",
                json!(format!("VERDICT: FAIL\n{PASS}")),
                silent.clone(),
                silent.clone(),
            ),
            Refusal,
        ),
        (
            "refusal without colon",
            make(
                "claude",
                json!("VERDICT REJECT"),
                full.clone(),
                silent.clone(),
            ),
            Refusal,
        ),
        (
            "refusal despite structured no verdict",
            make(
                "claude",
                json!("VERDICT: REJECT"),
                full.clone(),
                silent.clone(),
            ),
            Refusal,
        ),
        (
            "quoted and fenced dissent",
            make(
                "claude",
                json!(format!("> {HIGH}\n```text\nVERDICT: REJECT\n```\n{PASS}")),
                silent.clone(),
                silent.clone(),
            ),
            Counts,
        ),
        (
            "bound to another head",
            make(
                "claude",
                json!(format!("HEAD: another\n{PASS}")),
                silent.clone(),
                silent.clone(),
            ),
            NoEvidence,
        ),
        (
            "truncated answer without a decision",
            make(
                "claude",
                json!("c/lib.rs\nVERDICT: AC"),
                silent.clone(),
                silent.clone(),
            ),
            NoEvidence,
        ),
    ];
    cases[12].1["verdict"] = json!("no_verdict");
    for (harness, log) in [
        ("codex", codex),
        ("claude", claude),
        ("muse", muse),
        ("opencode", opencode),
    ] {
        let cut = format!("tial frame\"}}\n{log}");
        cases.extend([
            (
                harness,
                make(harness, json!(log), full.clone(), silent.clone()),
                Counts,
            ),
            (
                harness,
                make(harness, json!(cut), full.clone(), rerouted(json!(cut))),
                Counts,
            ),
        ]);
    }
    let mut wrong_family = make("claude", full.clone(), silent.clone(), silent.clone());
    wrong_family["served_family"] = json!("google");
    cases.push(("different family", wrong_family, NoEvidence));
    let mut unfinished = make("claude", high, silent.clone(), silent);
    unfinished["status"] = json!("running");
    cases.push(("unfinished run", unfinished, NoEvidence));
    for (name, row, expected) in cases {
        let effect = match stored_review(&row, HEAD, FAMILY) {
            StoredReview::Counts { .. } => Counts,
            StoredReview::Blocks { high: true, .. } => High,
            StoredReview::Blocks { high: false, .. } => Refusal,
            StoredReview::NoEvidence => NoEvidence,
        };
        assert_eq!(effect, expected, "{name}");
    }
}
