//! What a release by changed input compares: the item's definition and its spec packet.
use super::{policy::Input, Caller, Item, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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
        Ok(Input {
            tuple: digest(definition.to_string().as_bytes()),
            spec: self.spec_revision(&item.project, key)?,
        })
    }

    fn spec_revision(&self, project: &str, key: &str) -> Result<Option<String>> {
        let git = self.store.attr_or_none("ctx")?.attr_or_none("git")?;
        if !git.truth()? {
            return Ok(None);
        }
        let project = self.py.text(project)?;
        let path: Option<String> = git.method("repo_path", &[&project])?.decode_json()?;
        let reference: String = git.method("repo_ref", &[&project])?.decode_json()?;
        let id = key.rsplit(':').next().unwrap_or_default();
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        let Some(path) = path.filter(|_| !id.is_empty() && id.bytes().all(safe)) else {
            return Ok(None);
        };
        let files = ["md", "card.yaml", "tree.tsv"].map(|kind| format!("docs/specs/{id}.{kind}"));
        let listing = self.py.native(|| {
            pg_worker_core::git::git(
                std::path::Path::new(&path),
                &[
                    "ls-tree",
                    "--full-tree",
                    &reference,
                    "--",
                    &files[0],
                    &files[1],
                    &files[2],
                ],
            )
        });
        Ok(listing
            .ok()
            .filter(|listing| !listing.is_empty())
            .map(|listing| digest(listing.as_bytes())))
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
