//! Build the registered owner used by native review integration fixtures.
use pg_worker_core::hosts::HostRegistry;
use serde_json::json;
use std::{fs, path::Path};

/// Write the full registry that the production review admission reader validates.
pub fn write(config: &Path, owner: &str, state: &Path, repo: &Path) {
    let directory = config.join("plangraph");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("hosts.json");
    fs::write(&path, json!({
        "version":1,"self":owner,"hosts":[{
            "id":owner,"class":"worker","aliases":[],"transport":"ssh","os":"linux","state_dir":state,
            "caps":{"max_runs":8,"max_writers":2,"max_seats":4,"max_sessions":4,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{"review":0}},"session_mb":256,"roles":["review"],
            "repos":{"demo":{"root":repo,"worktrees_root":state.join("worktrees"),
                "remote":"https://example.invalid/demo.git","import_roots":[],"cache_env":{}}}
        }]
    }).to_string()).unwrap();
    let registry =
        HostRegistry::load(&path).expect("review fixture registry accepted by production");
    assert_eq!(
        registry.self_host().repos["demo"].root,
        repo.to_str().unwrap()
    );
}
