//! Assert the authenticated migration GO against the Keeper table and real migration command.
use super::*;

pub(super) fn check(
    keeper: &Keeper,
    admin: &mut Client,
    cell: &str,
    apply: impl Fn(&str) -> std::process::Output,
) {
    let principal = "INSERT INTO principals(name,role,projects,token_sha256,active) VALUES
        ('fixture-holder','l1','[\"project\"]','fixture-holder',1)";
    admin.batch_execute(principal).unwrap();
    keeper.configure(json!({"decision_source":"keeper"}));
    let router_required = "must be recorded by a router principal";
    let wrong_project = "must belong to the repository project";
    for (id, project, author, expected) in [
        (46i64, "project", "router", "already_installed"),
        (47, "other", "router", wrong_project),
        (48, "project", "fixture-holder", router_required),
        (49, "project", "", router_required),
    ] {
        let line = format!("| D-{id} | {project} | {cell} | router | fixture |");
        admin.execute(
            "INSERT INTO decision_rows(id,project,line,kind,recorded_by) VALUES ($1,$2,$3,'go',$4)",
            &[&id, &project, &line, &author],
        ).unwrap();
        let result = apply(&format!("D-{id}"));
        let success = id == 46;
        assert_eq!(result.status.success(), success, "{result:?}");
        let output = if success {
            &result.stdout
        } else {
            &result.stderr
        };
        let message = String::from_utf8_lossy(output);
        assert!(message.contains(expected), "{result:?}");
    }
}
