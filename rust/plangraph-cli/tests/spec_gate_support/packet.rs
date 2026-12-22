//! The one canonical spec packet of the claim gate's fixtures.
use serde_json::json;
use sha2::{Digest, Sha256};

/// The Markdown, card and tree of item `id`, writing `paths` from commit `base`.
pub fn packet(project: &str, id: &str, base: &str, paths: &[&str]) -> [String; 3] {
    let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let card = json!({"project":project,"cards":{(id):{"outcome":format!("{id} works"),
        "check_cmd":"true","write_set":paths,"read_set":[]}}})
    .to_string();
    let mut tree = String::from("path\tdisposition\trequired\trow IDs\tlabel\n");
    for path in paths {
        tree.push_str(&format!("{path}\twrite\tyes\tE1\tdesign\n"));
    }
    let md = format!(
        "# {id}\n\n- plan_source. plan SHA-256 {}\n- base commit. {base}\n\
         - evidence_after_deploy. none\n- card SHA-256. {}\n- tree SHA-256. {}\n\n\
         - E1. Run the command.\n| B1 | E1 | works | judged: reason / pass / proof |\n\n\
         Design of {id}.\n",
        digest(id),
        digest(&card),
        digest(&tree)
    );
    [md, card, tree]
}
