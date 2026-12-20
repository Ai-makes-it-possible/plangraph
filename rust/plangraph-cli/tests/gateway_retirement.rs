use pg_worker_core::{git_test_support, review_split::ReviewManifest};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};
use tempfile::TempDir;

const CHECKLIST: &str = include_str!("../../../docs/omniroute-workstation-retirement.md");
type Stage = (
    String,
    String,
    String,
    String,
    Option<bool>,
    String,
    Vec<String>,
);

/// Load the shipped checklist and select the ordered rows for a captured outcome.
fn steps(doc: &str, outcome: &str) -> Result<Vec<Stage>, String> {
    let (_, block) = doc
        .split_once("```json retirement-checklist\n")
        .ok_or("missing checklist")?;
    let (block, _) = block.split_once("\n```").ok_or("unclosed checklist")?;
    let stages: Vec<Stage> = serde_json::from_str(block).map_err(|e| e.to_string())?;
    let ids: BTreeSet<_> = stages.iter().map(|stage| stage.0.as_str()).collect();
    let required = "preflight outage rehearsal-restore rehearsal-verify return-central before-stop stop interrupted disable postflight unhealthy rollback-restore rollback-verify";
    ensure(
        ids.len() == stages.len() && required.split_whitespace().all(|id| ids.contains(id)),
        "checklist stages",
    )?;
    let stages: Vec<_> = stages
        .into_iter()
        .filter(|stage| stage.6.iter().any(|mode| mode == outcome))
        .collect();
    let final_step = match outcome {
        "dry-run" => "preflight",
        "rehearsal" => "return-central",
        "retired" | "resumed" => "postflight",
        "rolled-back" | "rolled-back-disabled" => "rollback-verify",
        _ => return Err("unknown retirement outcome".into()),
    };
    ensure(
        stages.last().is_some_and(|stage| stage.0 == final_step),
        "outcome checkpoint",
    )?;
    Ok(stages)
}

/// Report absent or inconsistent evidence.
fn ensure(ok: bool, label: &str) -> Result<(), String> {
    ok.then_some(())
        .ok_or_else(|| format!("invalid retirement evidence: {label}"))
}

/// Read a required, nonblank identifier.
fn field<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    row[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing {key}"))
}

/// Read an array without treating malformed input as empty.
fn rows<'a>(row: &'a Value, key: &str) -> Result<&'a [Value], String> {
    row[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("missing {key} rows"))
}

/// Interpret the allowed service read-back relative to the capture.
fn state(observed: &Value, expected: &str, captured: &Value) -> bool {
    match expected {
        "captured" => observed == captured,
        "off" => observed == false,
        "either" => observed.is_boolean(),
        _ => false,
    }
}

/// Exercise the real review gate, which invokes the split join reader for this exact-head approval.
fn gate(root: &Path, id: &str, head: &str, runs: &mut BTreeSet<String>) -> Result<(), String> {
    ensure(
        head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit()),
        "G1 head",
    )?;
    let repo = root.join(id);
    let stem = repo.join(".git/reviews").join(format!("approval-{head}"));
    let approval = fs::read_to_string(stem.with_extension("txt"))
        .map_err(|e| format!("{id} approval: {e}"))?;
    ensure(
        !approval.lines().any(|row| row.starts_with("SEAT ")),
        "G1 split approval",
    )?;
    let joined: Value = read_json(&stem.with_extension("joined.json"))?;
    let base = field(&joined["manifest"], "base")?;
    for seat in rows(&joined, "seats")? {
        ensure(
            runs.insert(field(seat, "run_id")?.to_owned()),
            "reused host witness",
        )?;
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    git_test_support::configure(&mut command, &repo);
    let out = command
        .args([
            "review",
            "--gate",
            "--head",
            head,
            "--base",
            base,
            "--max-fix-lines",
            "0",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    let verdict = String::from_utf8_lossy(&out.stdout);
    let reviewed = &head[..12];
    ensure(
        out.status.success()
            && verdict.starts_with(&format!(
                "REVIEW-GATE head={head} verdict=PASS reviewed {reviewed} by "
            )),
        &format!("{id} G1 gate: {verdict}"),
    )
}

/// Check the frozen proofs, receipt chain, service states and effective routes for every host.
fn replay(doc: &str, bundle: &Value, root: &Path) -> Result<(), String> {
    let steps = steps(doc, field(bundle, "outcome")?)?;
    let scope = &bundle["scope"];
    for key in [
        "inventory",
        "deploy",
        "policy",
        "upstream",
        "service",
        "data",
    ] {
        field(scope, key)?;
    }
    let initial = rows(bundle, "initial")?;
    ensure(
        initial.len() == 2 && initial.iter().all(Value::is_boolean),
        "initial service state",
    )?;
    let hosts = rows(bundle, "hosts")?;
    ensure(!hosts.is_empty(), "empty host inventory")?;
    let mut inventory = BTreeMap::new();
    for host in hosts {
        let id = field(host, "id")?;
        ensure(
            id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "host ID",
        )?;
        ensure(inventory.insert(id, host).is_none(), "duplicate host")?;
        for route in ["central", "retained"] {
            let settings = rows(host, route)?;
            let present = settings
                .iter()
                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()));
            ensure(settings.len() == 3 && present, route)?;
        }
        let g1 = &host["g1"];
        ensure(
            &g1["scope"] == scope && g1["client"] == host["central"][0],
            "G1 revisions",
        )?;
        for key in [
            "edge",
            "transport",
            "deploy",
            "drift_export",
            "drift_registry",
        ] {
            field(g1, key)?;
        }
    }
    let receipts = rows(bundle, "stages")?;
    ensure(steps.len() == receipts.len(), "receipt count")?;
    let mut seen = BTreeSet::new();
    let mut previous = &Value::Null;
    for ((step, route, active, enabled, healthy, act, _), row) in steps.iter().zip(receipts) {
        ensure(
            row.get("previous") == Some(previous)
                && seen.insert(field(row, "id")?)
                && row["step"] == step.as_str()
                && &row["scope"] == scope
                && row["act"] == act.as_str()
                && state(&row["active"], active, &initial[0])
                && state(&row["enabled"], enabled, &initial[1]),
            step,
        )?;
        previous = &row["id"];
        let mut missing = inventory.clone();
        let mut all_healthy = true;
        for entry in rows(row, "hosts")? {
            let host_id = field(entry, "id")?;
            let host = missing
                .remove(host_id)
                .ok_or("unexpected or duplicate host")?;
            ensure(
                !host[route].is_null()
                    && entry["route"] == host[route]
                    && entry["native_muse"] == false
                    && entry["direct_meta"] == false,
                host_id,
            )?;
            all_healthy &= entry["healthy"].as_bool().ok_or("missing route health")?;
        }
        let health_matches = healthy.is_none_or(|expected| all_healthy == expected);
        ensure(missing.is_empty() && health_matches, step)?;
    }
    let mut runs = BTreeSet::new();
    for (id, host) in inventory {
        gate(root, id, field(&host["g1"], "head")?, &mut runs)?;
    }
    Ok(())
}

/// Read an attended bundle or a joined receipt with contextual file errors.
fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Build a temporary review checkout and publish a split approval fixture for one host.
fn review_fixture(root: &Path, id: &str) -> String {
    let repo = root.join(id);
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--allow-empty", "-qm", "review"]);
    let head = git(&["rev-parse", "HEAD"]);
    let manifest = json!({"head":head,"base":base,"criteria_digest":"criteria","parts":[
        {"paths":["work.txt"],"hunks":[],"changed_lines":1,"file_count":1,"digest":"patch"},
        {"name":"integration","paths":["work.txt"],"hunks":[],"changed_lines":1,"file_count":1,"digest":"integration"}
    ]});
    let digest = ReviewManifest::deserialize(&manifest).unwrap().digest();
    let mut seats = Vec::new();
    for (family, leg) in [
        ("muse", "opencode-go-muse-ember"),
        ("deepseek", "opencode-go-deepseek-v4-flash"),
    ] {
        for (index, patch) in ["patch", "integration"].into_iter().enumerate() {
            let host = id.replace('-', "");
            seats.push(json!({
                "run_id":format!("run-{host}{family}{index}"),"status":"completed","role":"review","exit_code":0,
                "head_sha":head,"served_family":family,"served_model":"fixture","chosen_leg":{"id":leg,"family":family},
                "witness_kind":"response-side-gateway-call-log",
                "review_group":{"head":head,"manifest_digest":digest,"patch_digest":patch,"index":index+1},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: work.txt\nTEST-GAMING: no\nVERDICT: ACCEPT\n")
            }));
        }
    }
    let dir = repo.join(".git/reviews");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join(format!("approval-{head}.txt")),
        format!("BASE: {base}\nWRITER_FAMILIES: openai\nHEAD: {head}\nVERDICT: PASS\n"),
    )
    .unwrap();
    fs::write(
        dir.join(format!("approval-{head}.joined.json")),
        json!({"manifest":manifest,"manifest_digest":digest,"seats":seats}).to_string(),
    )
    .unwrap();
    head
}

/// Produce independent host proofs and simulate observations in checklist order.
fn fixture(outcome: &str) -> (TempDir, Value) {
    let root = TempDir::new().unwrap();
    let scope = json!({"inventory":"inventory-1","deploy":"deploy-1","policy":"policy-1",
        "upstream":"release-1","service":"gateway-service","data":"retained-volume"});
    let hosts: Vec<_> = ["node-a", "node-b"].into_iter().map(|id| json!({
        "id":id, "central":["central-revision","central-parent","central-child"],
        "retained":["retained-revision","retained-parent","retained-child"],
        "g1":{"head":review_fixture(root.path(),id),"scope":scope,"client":"central-revision",
            "edge":format!("edge-{id}"),"transport":format!("transport-{id}"),
            "deploy":format!("deploy-{id}"),"drift_export":format!("export-{id}"),
            "drift_registry":format!("registry-{id}")},
    })).collect();
    let stages: Vec<_> = steps(CHECKLIST, outcome).unwrap().into_iter().enumerate().map(
        |(i, (step, route, active, enabled, healthy, act, _))| {
            let readbacks: Vec<_> = hosts.iter().map(|host| json!({
                "id":host["id"],"route":host[&route],"healthy":healthy.unwrap_or(true),"native_muse":false,"direct_meta":false
            })).collect();
            json!({"id":format!("receipt-{}", i+1),"previous":(i>0).then(||format!("receipt-{i}")),
                "step":step,"scope":scope,"active":active!="off","enabled":enabled!="off",
                "act":act,"hosts":readbacks})
        }).collect();
    (
        root,
        json!({"outcome":outcome,"scope":scope,"initial":[true,true],"hosts":hosts,"stages":stages}),
    )
}

/// Refuse missing, stale or ambiguous evidence and inventory or rehearsal drift.
#[test]
fn retirement_preflight() {
    let (root, dry) = fixture("dry-run");
    assert_eq!(dry["stages"][0]["act"], "read");
    replay(CHECKLIST, &dry, root.path()).unwrap();
    for (path, value) in [
        ("/hosts/1/g1/transport", Value::Null),
        ("/hosts/1/g1/head", json!("stale")),
        ("/hosts/1/id", dry["hosts"][0]["id"].clone()),
        ("/stages/0/scope/inventory", json!("changed")),
    ] {
        let mut bad = dry.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(replay(CHECKLIST, &bad, root.path()).is_err(), "{path}");
    }
    let (root, mut bad) = fixture("rehearsal");
    bad["stages"][3]["hosts"][1]["healthy"] = json!(false);
    assert!(replay(CHECKLIST, &bad, root.path()).is_err());
}

/// Refuse an incomplete procedure, a changed volume and a rollback that leaves central settings.
#[test]
fn workstation_gateway_retired() {
    let (root, retired) = fixture("retired");
    replay(CHECKLIST, &retired, root.path()).unwrap();
    for step in ["disable", "rollback-restore"] {
        let broken: Vec<_> = CHECKLIST
            .lines()
            .filter(|line| !line.starts_with(&format!("    [\"{step}\"")))
            .collect();
        assert!(
            replay(&broken.join("\n"), &retired, root.path()).is_err(),
            "{step}"
        );
    }
    for (outcome, path, value) in [
        ("retired", "/stages/8/active", json!(true)),
        ("retired", "/stages/8/enabled", json!(true)),
        ("resumed", "/stages/7/active", json!(true)),
        (
            "rolled-back",
            "/stages/9/hosts/0/route/0",
            json!("central-revision"),
        ),
        (
            "rolled-back-disabled",
            "/stages/10/hosts/0/direct_meta",
            json!(true),
        ),
    ] {
        let (root, mut bundle) = fixture(outcome);
        replay(CHECKLIST, &bundle, root.path()).unwrap();
        *bundle.pointer_mut(path).unwrap() = value;
        assert!(
            replay(CHECKLIST, &bundle, root.path()).is_err(),
            "{outcome} {path}"
        );
    }
    let mut bad = retired;
    bad["stages"][8]["scope"]["data"] = json!("different-volume");
    assert!(replay(CHECKLIST, &bad, root.path()).is_err());
}

/// Replay explicit sanitized input or exercise the same file-input path with synthetic receipts.
#[test]
fn retirement_receipt_replay() {
    let run = |path: &Path| {
        replay(
            CHECKLIST,
            &read_json(path)?,
            path.parent().ok_or("missing bundle directory")?,
        )
    };
    if let Some(path) = std::env::var_os("PLANGRAPH_RETIREMENT_RECEIPTS") {
        run(Path::new(&path)).unwrap();
    } else {
        let (root, mut bundle) = fixture("rehearsal");
        let path = root.path().join("receipts.json");
        fs::write(&path, bundle.to_string()).unwrap();
        run(&path).unwrap();
        bundle["stages"].as_array_mut().unwrap().swap(2, 3);
        fs::write(&path, bundle.to_string()).unwrap();
        assert!(run(&path).is_err());
    }
}
