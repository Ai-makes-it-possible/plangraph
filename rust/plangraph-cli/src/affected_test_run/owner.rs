//! Host-sweep evidence when a standalone affected runner is killed before it can clean up.
use pg_worker_core::run::{
    finalize::now,
    group_unix::proc_start_time,
    record::{new_run_id, run_dir, HELPER_OWNER_ENV},
    record_io::atomic_write_private,
};
use serde_json::{json, Value};
use std::{
    env, io,
    path::{Path, PathBuf},
};

pub(super) struct Owner {
    path: PathBuf,
    row: Value,
}

impl Owner {
    pub(super) fn register() -> Option<Self> {
        if env::var_os(HELPER_OWNER_ENV).is_some_and(|value| !value.is_empty()) {
            return None;
        }
        let state = env::var_os("PLANGRAPH_SPAWN_STATE")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_STATE_HOME")
                    .filter(|p| !p.is_empty())
                    .map(|p| PathBuf::from(p).join("plangraph"))
            })
            .or_else(|| env::home_dir().map(|home| home.join(".local/state/plangraph")))?;
        let state = std::path::absolute(state).ok()?;
        let pid = std::process::id();
        let start = proc_start_time(Path::new("/proc"), pid)?;
        let id = new_run_id();
        let path = run_dir(&state, &id).ok()?.join("record.json");
        let row = json!({
            "run_id": id, "run_kind": "affected-tests", "status": "running",
            "host": pg_worker_core::cargo_pool::host_name(), "started": now(),
            "pid": pid, "pid_start": start
        });
        let owner = Self { path, row };
        owner.save().ok()?;
        Some(owner)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn finish(mut self, code: i32) -> io::Result<()> {
        self.row["status"] = json!(if code == 0 { "completed" } else { "failed" });
        self.row["ended"] = json!(now());
        self.row["exit_code"] = json!(code);
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        atomic_write_private(&self.path, &serde_json::to_vec(&self.row)?)
    }
}
