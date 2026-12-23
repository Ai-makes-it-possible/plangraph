//! Replay the planner's eligibility inputs before ranking or seat selection.

use pg_worker_core::routing_policy::{
    checked_launch_program, project_candidates, LegTransportFacts, GATEWAY_TRANSPORT_DISABLED,
};
use serde_json::{json, Value};

const NOW: f64 = 1_797_638_400.0;
const REVIEW: &[&str] = &["review"];
const LEGS_SOURCE: &str = include_str!("../../../src/plangraph/planner/legs.py");
/// Inputs, clocks and results of one `plan_spawn` run over `DEFAULT_LEGS` rows.
const RECORDED_PLAN_SPAWN: &str = include_str!("fixtures/gateway_route_plan_parity.json");

/// Return the quoted strings of a source fragment.
fn quoted(source: &str) -> Vec<&str> {
    source.split('"').skip(1).step_by(2).collect()
}

/// Read one literally declared `DEFAULT_LEGS` row from the planner source.
fn source_leg(id: &str) -> LegTransportFacts {
    let (_, table) = LEGS_SOURCE.split_once("\nDEFAULT_LEGS = (\n").unwrap();
    let (table, _) = table.split_once("\n)\n").unwrap();
    let (_, row) = table.split_once(&format!("Leg(\"{id}\",")).unwrap();
    let fields = quoted(row);
    let (_, roles) = row.split_once("roles=(").unwrap();
    let roles = quoted(roles.split_once(')').unwrap().0);
    LegTransportFacts::new(id, fields[1], fields[1], None, fields[2], &roles)
}

/// Build a resolved leg from the recorded role-specific fixture rows.
fn leg(id: &str, harness: &str, model: &str, roles: &[&str]) -> LegTransportFacts {
    LegTransportFacts::new(id, harness, harness, None, model, roles)
}

/// Build an OpenCode row serving review.
fn opencode(id: &str, model: &str) -> LegTransportFacts {
    leg(id, "opencode", model, REVIEW)
}

/// Compare candidate order without involving downstream ranking.
fn ids<'a>(rows: &[&'a LegTransportFacts]) -> Vec<&'a str> {
    rows.iter().map(|row| row.id()).collect()
}

/// Compare the exact disabled skip record the route reporter consumes.
fn disabled(id: &str, transport: &str) -> Value {
    let reason = format!("{transport} transport is permanently disabled");
    json!({
        "leg": id, "reason": format!("disabled: {reason}"),
        "code": "gateway_transport_disabled",
        "evidence": {"kind": "leg_disabled", "reason": reason},
    })
}

/// Default, installed and saved inputs use one transport policy, even with credentials.
#[test]
fn default_installed_and_stale_transport_reasons() {
    let catalog: Value =
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
    let providers = &catalog["providers"];
    let vendor_model = catalog["routes"]["l1-orchestrator-clean"]["legs"][0]
        .as_str()
        .unwrap();
    let zen_model = catalog["routes"]["spark-1.3-contributor"]["legs"][0]
        .as_str()
        .unwrap();
    let defaults = [
        source_leg("opencode-console-muse-spark"),
        source_leg("opencode-meta-muse-ember"),
        source_leg("opencode-go-muse-ember"),
    ];
    let direct = &providers["meta_api"];
    let installed = [
        opencode(
            "gateway-alias",
            &format!(
                "{}/muse-spark-1.3-contributor",
                direct["model_prefix"].as_str().unwrap()
            ),
        ),
        LegTransportFacts::new(
            "credential-present",
            "opencode",
            "opencode",
            Some(direct["id"].as_str().unwrap()),
            "muse-spark-1.3-contributor",
            REVIEW,
        ),
        LegTransportFacts::new("native", " MuSe ", "launcher", None, "spark", REVIEW),
        LegTransportFacts::new(
            "native-executable",
            "custom",
            r"C:\bin\MUSE.EXE",
            None,
            "spark",
            REVIEW,
        ),
        opencode("zen", zen_model),
        opencode("vendor", vendor_model),
        LegTransportFacts::new(
            "resolved-vendor",
            "opencode",
            "opencode",
            Some(providers["openrouter"]["id"].as_str().unwrap()),
            vendor_model.split_once('/').unwrap().1,
            REVIEW,
        ),
        leg(
            "unrelated",
            "opencode-muse",
            "other/console-meta/spark",
            REVIEW,
        ),
        opencode("shared", "opencode-go/muse-ember-1.1-free"),
    ];
    let restored = [
        opencode("stale-meta", "meta_api/muse-spark-1.3-contributor")
            .with_disable(None, Some(NOW - 1.0)),
        leg("stale-muse", "muse", "spark", REVIEW),
        opencode("shared", vendor_model),
        opencode("stale-only", vendor_model),
    ];
    let result = project_candidates(&defaults, &installed, &restored, "review", NOW);
    assert_eq!(
        ids(&result.eligible),
        [
            "opencode-go-muse-ember",
            "zen",
            "vendor",
            "resolved-vendor",
            "unrelated",
            "shared"
        ]
    );
    let skips = serde_json::to_value(&result.skipped).unwrap();
    assert_eq!(
        skips,
        json!([
            disabled("opencode-console-muse-spark", "direct Meta API"),
            disabled("opencode-meta-muse-ember", "direct Meta API"),
            disabled("gateway-alias", "direct Meta API"),
            disabled("credential-present", "direct Meta API"),
            disabled("native", "native Muse CLI"),
            disabled("native-executable", "native Muse CLI"),
            disabled("stale-meta", "direct Meta API"),
            disabled("stale-muse", "native Muse CLI"),
            {"leg": "stale-only", "reason": "no current launch binding", "code": "stale_binding"},
        ])
    );
    let conflict = result.require_binding(&restored[2]).unwrap_err();
    assert_eq!(conflict.leg, "shared");
    assert_eq!(conflict.code, Some("conflicting_binding"));
    assert_eq!(
        result
            .require_binding(installed.last().unwrap())
            .unwrap()
            .id(),
        "shared"
    );
    assert_eq!(
        serde_json::to_value(result.require_binding(&restored[0]).unwrap_err()).unwrap(),
        disabled("stale-meta", "direct Meta API")
    );
}

/// Build the facts of a recorded planner row, without its disabled state.
fn recorded_leg(row: &Value) -> LegTransportFacts {
    let text = |field: &str| row[field].as_str().unwrap();
    let roles: Vec<_> = row["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role.as_str().unwrap())
        .collect();
    let harness = text("harness");
    LegTransportFacts::new(text("id"), harness, harness, None, text("model"), &roles)
}

/// The projection keeps the order, holds and expiry of `plan_spawn`; the writer-family and
/// repository-tool exclusions stay downstream, and the Meta rows are refused by both.
#[test]
fn eligible_role_order_and_expiry_match_recorded_plan_spawn() {
    let recorded: Value = serde_json::from_str(RECORDED_PLAN_SPAWN).unwrap();
    let mut clocks = 0;
    for case in recorded["cases"].as_array().unwrap() {
        let role = case["role"].as_str().unwrap();
        let rows = case["legs"].as_array().unwrap();
        let defaults: Vec<_> = rows.iter().map(recorded_leg).collect();
        let installed: Vec<_> = rows
            .iter()
            .map(|row| {
                recorded_leg(row).with_disable(row["disabled"].as_str(), row["expires"].as_f64())
            })
            .collect();
        for run in case["runs"].as_array().unwrap() {
            let now = run["now"].as_f64().unwrap();
            let result = project_candidates(&defaults, &installed, &[], role, now);
            let planned: Vec<_> = run["legs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap())
                .collect();
            let (held, downstream): (Vec<&Value>, Vec<&Value>) = run["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .partition(|skip| skip["evidence"]["kind"] == "leg_disabled");
            let downstream: Vec<_> = downstream
                .iter()
                .map(|skip| skip["leg"].as_str().unwrap())
                .collect();
            let (permanent, temporary): (Vec<_>, Vec<_>) = result
                .skipped
                .iter()
                .partition(|skip| skip.code == Some(GATEWAY_TRANSPORT_DISABLED));
            let eligible = ids(&result.eligible);
            let kept: Vec<_> = eligible
                .iter()
                .copied()
                .filter(|id| !downstream.contains(id))
                .collect();
            assert_eq!(kept, planned, "{role} at {now}");
            assert_eq!(json!(temporary), json!(held), "{role} at {now}");
            for skip in &permanent {
                assert!(downstream.contains(&skip.leg.as_str()), "{}", skip.leg);
            }
            for id in &downstream {
                assert!(
                    eligible.contains(id) || permanent.iter().any(|skip| skip.leg == *id),
                    "{id} at {now}"
                );
            }
            if role == "review" {
                assert_eq!(
                    permanent.iter().map(|skip| &skip.leg).collect::<Vec<_>>(),
                    ["opencode-console-muse-spark", "opencode-meta-muse-ember"]
                );
                // The second row is held until the recorded expiry.
                assert_eq!(
                    result.require_binding(&defaults[1]).is_ok(),
                    planned.contains(&defaults[1].id())
                );
            }
            clocks += 1;
        }
    }
    assert_eq!(clocks, 4);
}

/// A bare program name that resolves to the native Muse CLI is refused before launch.
#[cfg(unix)]
#[test]
fn launch_program_is_refused_by_the_file_it_resolves_to() {
    use pg_worker_core::executable_test_support::write_executable;

    let dir = tempfile::tempdir().unwrap();
    write_executable(dir.path().join("muse"), "#!/bin/sh\n");
    write_executable(dir.path().join("client"), "#!/bin/sh\n");
    std::os::unix::fs::symlink("muse", dir.path().join("alias")).unwrap();
    let check = |name: &str| {
        checked_launch_program(name.as_ref(), dir.path(), Some(dir.path().as_os_str()))
    };
    assert_eq!(
        check("alias").unwrap_err().code,
        Some(GATEWAY_TRANSPORT_DISABLED)
    );
    assert_eq!(check("client").unwrap(), Some(dir.path().join("client")));
}

/// Every name on the way to the target is judged, not only the first and the last.
#[cfg(unix)]
#[test]
fn launch_program_is_refused_by_any_name_in_its_link_chain() {
    use pg_worker_core::executable_test_support::write_executable;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("lib")).unwrap();
    write_executable(dir.path().join("entry"), "#!/bin/sh\n");
    symlink(dir.path().join("entry"), dir.path().join("lib/muse")).unwrap();
    symlink("lib/muse", dir.path().join("alias")).unwrap();
    for program in ["alias", "./alias"] {
        let refusal =
            checked_launch_program(program.as_ref(), dir.path(), Some(dir.path().as_os_str()));
        assert_eq!(
            refusal.unwrap_err().code,
            Some(GATEWAY_TRANSPORT_DISABLED),
            "{program}"
        );
    }
}

/// A multi-call program picks its tool from the name it was started by.
#[cfg(unix)]
#[test]
fn launch_program_keeps_the_name_it_was_found_by() {
    use pg_worker_core::executable_test_support::write_executable;

    let dir = tempfile::tempdir().unwrap();
    write_executable(dir.path().join("proxy"), "#!/bin/sh\n");
    std::os::unix::fs::symlink("proxy", dir.path().join("tool")).unwrap();
    for program in ["tool", "./tool"] {
        let found =
            checked_launch_program(program.as_ref(), dir.path(), Some(dir.path().as_os_str()));
        assert_eq!(found.unwrap(), Some(dir.path().join("tool")), "{program}");
    }
}

/// A directory or a file without execute permission is not a program, however it is named.
#[cfg(unix)]
#[test]
fn launch_program_ignores_an_explicit_path_that_cannot_run() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    std::fs::write(dir.path().join("plain"), "data").unwrap();
    let absolute = dir.path().join("plain");
    for program in [
        "./folder".as_ref(),
        "./plain".as_ref(),
        absolute.as_os_str(),
    ] {
        let found = checked_launch_program(program, dir.path(), None);
        assert_eq!(found.unwrap(), None, "{program:?}");
    }
}
