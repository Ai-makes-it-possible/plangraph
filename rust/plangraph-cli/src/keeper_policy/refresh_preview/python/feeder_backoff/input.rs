//! What a release by changed input compares: the item's definition and its spec packet.
use super::{policy::Input, Caller, Item, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// All spec reads of one request share this, because they run under the Keeper's request lock.
pub(super) const GIT_LIMIT: Duration = Duration::from_secs(5);

impl Caller<'_, '_> {
    /// The Keeper definition of the item and the blobs of its spec packet on main.
    pub(super) fn input(&self, key: &str, item: &Item<'_>) -> Result<Input> {
        let field = |name: &str| -> Result<Value> {
            item.row
                .method("get", &[&self.py.text(name)?])?
                .decode_json()
        };
        let mut card = self.query("SELECT * FROM cards WHERE key=?", Some(key))?;
        for row in card.iter_mut().filter_map(Value::as_object_mut) {
            row.remove("updated_at");
            row.remove("key");
        }
        let definition = json!([
            field("title")?,
            field("description")?,
            field("done_criteria")?,
            field("depends_on")?,
            card
        ]);
        let id = key.rsplit(':').next().unwrap_or_default();
        Ok(Input {
            tuple: digest(definition.to_string().as_bytes()),
            spec: self.packet(&item.project, id)?,
        })
    }

    /// The digest of the item's packet entries on main. A failed read is an error: only a
    /// successful one may say the packet is absent.
    fn packet(&self, project: &str, id: &str) -> Result<Option<String>> {
        let git = self.store.attr_or_none("ctx")?.attr_or_none("git")?;
        if !git.truth()? {
            return Ok(None);
        }
        let project = self.py.text(project)?;
        let path: Option<String> = git.method("repo_path", &[&project])?.decode_json()?;
        let reference: String = git.method("repo_ref", &[&project])?.decode_json()?;
        let Some(path) = path else {
            return Ok(None);
        };
        // Named files only: a directory listing would outgrow the bounded command output.
        let files =
            [".md", ".card.yaml", ".tree.tsv"].map(|suffix| format!("docs/specs/{id}{suffix}"));
        let left = self.git_until.saturating_duration_since(Instant::now());
        let listed = self.py.native(|| {
            pg_worker_core::host_command::capture(
                Command::new("git")
                    .current_dir(&path)
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .stdin(Stdio::null())
                    .args(["--literal-pathspecs", "ls-tree", "--full-tree"])
                    .args([&reference, "--"])
                    .args(&files),
                left,
            )
        });
        let listed = listed
            .ok()
            .filter(|out| out.status.success())
            .ok_or("feeder_backoff: cannot read the spec packet on main")?;
        Ok((!listed.stdout.is_empty()).then(|| digest(&listed.stdout)))
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
