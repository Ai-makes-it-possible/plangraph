//! Build reproducible protected review generations for Keeper tests.
use super::Keeper;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

impl Keeper {
    /// Persist a complete generation using the same canonical bindings as the producer.
    pub(in super::super) fn bundle(&self, request: &mut Value, group: &str) -> PathBuf {
        use pg_worker_core::review_split::{digest, ReviewManifest, ReviewPart};
        let key = request["key"].clone();
        let owned_path = "sample.rs";
        let mut manifest = ReviewManifest {
            base: self.base.clone(),
            head: self.head.clone(),
            criteria_digest: String::new(),
            parts: vec![],
        };
        for (name, path) in [(None, owned_path), (Some("integration".into()), owned_path)] {
            manifest.parts.push(ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![path.into()],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: digest(path.as_bytes()),
            });
        }
        let md = manifest.digest();
        let mut roster = Vec::new();
        let mut checked = Vec::new();
        for row in request["families"].as_array_mut().unwrap() {
            let run = row["source_run_ids"][0].clone();
            let part = &manifest.parts[0];
            let verdict = row["verdict"].as_str().unwrap();
            let answer = format!(
                "FILES READ: {owned_path}\nHEAD: {}\nVERDICT: {verdict}\n",
                manifest.head
            );
            let result = json!({"version":1,"run_id":run,"repository":"demo","base":manifest.base,"head":manifest.head,
                "attempt":1,"part":{"manifest_digest":md,"index":1,"patch_digest":part.digest,
                "seat_group":group,"paths":part.paths},"answer":answer,"answer_bytes":answer.len(),
                "verdict":verdict,"witness":{"kind":"cli_reported","finish_reason":"stop","model":"fixture","family":row["family"]},
                "answer_digest":digest(answer.as_bytes())});
            let record = digest(&serde_json::to_vec(&result).unwrap());
            let delivery = digest(
                &serde_json::to_vec(&json!([md, 1, part.digest, group, run, 1, record])).unwrap(),
            );
            roster.push(
                json!({"run_id":run,"attempt_id":1,"family":row["family"],"index":1,
                "record_digest":record,"delivery_digest":delivery}),
            );
            checked.push(result);
            row["source_proofs"][0]["record_digest"] = json!(record);
            row["source_proofs"][0]["delivery_digest"] = json!(delivery);
        }
        let binding = json!({"key":key,"head":manifest.head,"epoch":request["epoch"],"round":request["round"]});
        let membership = json!({"version":1,"repository":"demo","base":manifest.base,"head":manifest.head,
            "manifest_digest":md,"paths":{owned_path:{"kind":"owned","binding":key}},
            "bindings":{key.as_str().unwrap():binding}});
        let rd = digest(&serde_json::to_vec(&roster).unwrap());
        request["manifest_digest"] = json!(md);
        request["roster_digest"] = json!(rd);
        request["membership_digest"] = json!(digest(&serde_json::to_vec(&membership).unwrap()));
        let id = digest(
            &serde_json::to_vec(&json!(["demo", manifest.base, manifest.head, md, rd])).unwrap(),
        );
        let bundle = self.root.path().join(&id);
        fs::create_dir_all(&bundle).unwrap();
        let full = json!({"version":1,"key":id,"manifest":manifest,"membership":membership,
            "roster":roster,"checked_results":checked,"requests":[request]})
        .to_string();
        let compact =
            json!({"version":1,"key":id,"locator":"full.json","digest":digest(full.as_bytes())});
        fs::write(bundle.join("full.json"), full).unwrap();
        fs::write(bundle.join("compact.json"), compact.to_string()).unwrap();
        fs::write(bundle.join("requests.json"), json!([request]).to_string()).unwrap();
        bundle
    }
}
