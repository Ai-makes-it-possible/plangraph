//! What a release by changed input compares: the item's definition and its spec packet.
use super::{policy::Input, Caller, Item, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The read runs under the Keeper's request lock.
const GIT_LIMIT: Duration = Duration::from_secs(5);

/// Each project's spec files on main, by item ID, listed once per request.
pub(super) type Packets = BTreeMap<String, BTreeMap<String, String>>;

impl Caller<'_, '_> {
    /// The Keeper definition of the item and the blobs of its spec packet on main.
    pub(super) fn input(&self, key: &str, item: &Item<'_>, packets: &mut Packets) -> Result<Input> {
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
        if !packets.contains_key(&item.project) {
            let listed = self.spec_files(&item.project)?;
            packets.insert(item.project.clone(), listed);
        }
        let id = key.rsplit(':').next().unwrap_or_default();
        Ok(Input {
            tuple: digest(definition.to_string().as_bytes()),
            spec: packets[&item.project]
                .get(id)
                .map(|files| digest(files.as_bytes())),
        })
    }

    /// A failed read is an error: only a successful listing may say a packet is absent.
    fn spec_files(&self, project: &str) -> Result<BTreeMap<String, String>> {
        let git = self.store.attr_or_none("ctx")?.attr_or_none("git")?;
        if !git.truth()? {
            return Ok(BTreeMap::new());
        }
        let project = self.py.text(project)?;
        let path: Option<String> = git.method("repo_path", &[&project])?.decode_json()?;
        let reference: String = git.method("repo_ref", &[&project])?.decode_json()?;
        let Some(path) = path else {
            return Ok(BTreeMap::new());
        };
        let listed = self.py.native(|| {
            pg_worker_core::host_command::capture(
                Command::new("git")
                    .current_dir(&path)
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .stdin(Stdio::null())
                    .args(["ls-tree", "--full-tree", &reference, "--", "docs/specs/"]),
                GIT_LIMIT,
            )
        });
        let listed = listed
            .ok()
            .filter(|out| out.status.success())
            .ok_or("feeder_backoff: cannot read the spec packets on main")?;
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        for line in String::from_utf8_lossy(&listed.stdout).lines() {
            let Some((_, name)) = line.split_once("\tdocs/specs/") else {
                continue;
            };
            let id = [".md", ".card.yaml", ".tree.tsv"]
                .iter()
                .find_map(|suffix| name.strip_suffix(suffix));
            if let Some(id) = id {
                let lines = files.entry(id.to_owned()).or_default();
                lines.push_str(line);
                lines.push('\n');
            }
        }
        Ok(files)
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
