//! One table of seat answers read by the join, the stored receipt and the Keeper attribution.
use super::{attribution, *};
use pg_worker_core::review_split::{
    compact_receipt, validate_review_join, ReviewPart, SeatVerdict,
};

/// The answer line, whether it is a finding, and whether it names a file and line.
const CASES: [(&str, bool); 12] = [
    ("HIGH a dir/lib.rs:8 description", true),
    ("HIGH reader notes/caller.rs:19 - incompatible reader", true),
    ("MED src/lib.rs:8-12 - a line range", true),
    ("FINDING: HIGH src/lib.rs:8 - stale caller", true),
    ("FINDING: MED src/lib.rs - no line given", true),
    ("MED: N/A", false),
    ("HIGH: none", false),
    ("FINDING: HIGH none", false),
    ("MED: see client/server handling", false),
    ("HIGH and/or nothing here", false),
    ("HIGH priority note: see src/lib.rs:8 here", false),
    ("LOW src/lib.rs:8 - wording", false),
];

const PATHS: [&str; 3] = ["a dir/lib.rs", "reader notes/caller.rs", "src/lib.rs"];

fn manifest() -> ReviewManifest {
    ReviewManifest {
        head: "b".repeat(40),
        base: "a".repeat(40),
        criteria_digest: "fixture".into(),
        parts: [None, Some("integration")]
            .into_iter()
            .map(|name| ReviewPart {
                name: name.map(str::to_owned),
                dependency_digest: String::new(),
                paths: PATHS.map(str::to_owned).to_vec(),
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "c".repeat(64),
            })
            .collect(),
    }
}

/// Two passing seats whose first answer carries the line under test.
fn group(line: &str) -> Value {
    let manifest = manifest();
    let seats: Vec<_> = (0..2)
        .map(|index| {
            let extra = if index == 0 { line } else { "" };
            json!({"run_id":format!("run-{:032x}", index + 1),"role":"review","status":"completed",
                "exit_code":0,"head_sha":manifest.head,"served_family":"muse",
                "served_model":"fixture","witness_kind":"response-side-gateway-call-log",
                "chosen_leg":{"id":"opencode-go-muse-ember","family":"muse"},
                "review_group":{"index":index+1,"head":manifest.head,"paths":PATHS,
                    "manifest_digest":manifest.digest(),"patch_digest":"c".repeat(64)},
                "stdout_tail":format!(
                    "HEAD: {}\nFILES READ: src/lib.rs\nTEST-GAMING: no\n{extra}\nVERDICT: PASS\n",
                    manifest.head)})
        })
        .collect();
    json!({"manifest":manifest,"manifest_digest":manifest.digest(),"seats":seats})
}

#[test]
fn join_receipt_and_attribution_read_one_answer_the_same_way() {
    let manifest = manifest();
    let admission = Admission {
        unmatched: Default::default(),
        repository: "demo".into(),
        url: String::new(),
        proof_root: PathBuf::new(),
        bindings: Default::default(),
        membership: PATHS
            .map(|path| (path.into(), ReviewPathOwnership::Owned("demo:A".into())))
            .into(),
        integration: Default::default(),
    };
    for (line, blocks) in CASES {
        let group = group(line);
        let joined = validate_review_join(&group, &manifest.head, &[]).unwrap();
        let expected = if blocks {
            SeatVerdict::RequestChanges
        } else {
            SeatVerdict::Pass
        };
        assert_eq!(joined, expected, "join: {line}");
        let stored = compact_receipt(&group)["seats"][0]["stdout_tail"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            stored.ends_with(&format!("VERDICT: {}\n", expected.as_str())),
            "receipt: {line}: {stored}"
        );
        let answer = format!("{line}\nVERDICT: PASS\n");
        let (findings, holds, passed) =
            attribution::attribution(&admission, 0, &manifest, &answer, &json!("PASS"));
        assert_eq!(passed, !blocks, "attribution verdict: {line}");
        // A cited finding reaches the Keeper as dissent. An uncited one holds its owners.
        let dissent = findings.iter().any(|(found, _)| found.severity != "LOW");
        assert_eq!(dissent || !holds.is_empty(), blocks, "attribution: {line}");
    }
}

/// A family that dissented on a part gives no pass for it, also to an item its finding spares.
#[test]
fn a_family_that_blocks_a_part_covers_no_item_of_that_part() {
    let manifest = manifest();
    let admission = Admission {
        unmatched: Default::default(),
        repository: "demo".into(),
        url: String::new(),
        proof_root: PathBuf::new(),
        bindings: [("demo:B", 2), ("demo:A", 1)]
            .map(|(key, epoch)| {
                let binding = Binding {
                    key: key.into(),
                    head: manifest.head.clone(),
                    epoch,
                    round: 1,
                };
                (key.to_owned(), binding)
            })
            .into(),
        membership: [("src/lib.rs", "demo:A"), ("a dir/lib.rs", "demo:B")]
            .map(|(path, item)| (path.into(), ReviewPathOwnership::Owned(item.into())))
            .into(),
        integration: Default::default(),
    };
    let finding = "FINDING: HIGH src/lib.rs:8 - only the first item";
    let votes: Vec<_> = [(0, finding), (0, ""), (1, "")]
        .into_iter()
        .enumerate()
        .map(|(run, (index, answer))| {
            let verdict = json!("PASS");
            let (findings, holds, pass) =
                attribution::attribution(&admission, index, &manifest, answer, &verdict);
            Vote {
                outcome: json!({"verdict":verdict}),
                findings,
                holds,
                family: "muse".into(),
                pass,
                index,
                run: format!("run-fixture{run}"),
                attempt: 1,
                record_digest: "e".repeat(64),
                delivery_digest: "f".repeat(64),
            }
        })
        .collect();
    let (requests, holds) = attribution::requests_for(
        &admission,
        &manifest,
        &votes,
        (1, false),
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["key"], "demo:A");
    assert_eq!(requests[0]["families"][0]["verdict"], "REQUEST_CHANGES");
    assert_eq!(holds["demo:B"], "insufficient_item_coverage");
}
