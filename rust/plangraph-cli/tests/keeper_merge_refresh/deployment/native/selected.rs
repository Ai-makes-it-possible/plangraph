//! Field selection drops `state` from rows, so effective counts must come from the store.
use super::{json, Command, Keeper, Value, INSTALL};

/// HTTP has no snapshot selectors yet: a child with the fixture's environment reads the store.
#[test]
fn selected_snapshot_fields_keep_effective_counts() {
    const SCHEMA: &str = "PG_SELECTED_SNAPSHOT_SCHEMA";
    const ANSWER: &str = "SELECTED ";
    if let Ok(schema) = std::env::var(SCHEMA) {
        let snapshot = plangraph_cli::keeper_policy::selected_snapshot(&schema, "title").unwrap();
        println!("{ANSWER}{snapshot}");
        return;
    }
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.db.batch_execute(INSTALL).unwrap();
    keeper
        .db
        .batch_execute(
            "INSERT INTO items(key,project,id,title,state) VALUES
               ('demo:SHIPPED','demo','SHIPPED','Shipped','done'),
               ('demo:MERGED','demo','MERGED','Merged','done'),
               ('demo:OPEN','demo','OPEN','Open','open');
             INSERT INTO keeper_deployment(key,epoch,close_seq,disposition)
               VALUES ('demo:SHIPPED',0,0,'deployed')",
        )
        .unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    keeper.python_env(&mut child);
    let output = child
        .args(["--exact", "--nocapture"])
        .arg(format!(
            "{module}::selected_snapshot_fields_keep_effective_counts"
        ))
        .env(SCHEMA, &keeper.schema)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (_, answer) = stdout
        .lines()
        .find_map(|line| line.split_once(ANSWER))
        .unwrap_or_else(|| panic!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr)));
    let snapshot: Value = serde_json::from_str(answer).unwrap();
    assert_eq!(
        snapshot["items"],
        json!([
            {"key":"demo:MERGED","title":"Merged"},
            {"key":"demo:SHIPPED","title":"Shipped"}
        ])
    );
    assert_eq!(
        snapshot["effective_counts"],
        json!({"states":{"deployed":1,"done":1},"done":1,"deployed":1,"completed":2})
    );
}
