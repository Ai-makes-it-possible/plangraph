use std::path::Path;

use serde_json::Value;

/// Read the production inventory without starting platform-specific replay processes.
pub(super) fn read(root: &Path) -> Value {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let output = super::test_python::command()
        .current_dir(&tools)
        .args(["-c", "from merge_batch_plan import replay_inventory; from pathlib import Path; import json, sys; print(json.dumps(replay_inventory(Path(sys.argv[1]), 'HEAD^', 'HEAD')))"])
        .arg(root).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}
