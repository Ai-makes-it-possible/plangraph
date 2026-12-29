use super::question_digest;
use serde_json::json;
use sha2::{Digest, Sha256};

/// The example the page tests too.
#[test]
fn a_question_has_the_digest_the_page_computes() {
    let item = json!({"title": "Which colour?", "description": "Two signs.\nÄ",
        "choices": {"default": "blue", "deadline": null, "blocks": null, "options": [
            {"id": "blue", "label": "Blue", "consequence": "Reads well"},
            {"id": "green", "label": "Green"}]}});
    assert_eq!(
        question_digest(&item),
        "c70c882c7d7f8d417f0973b40afd25cd20df3357e258d059acc35c87eedd75be"
    );
    // Without choices the list ends after the default.
    let bare = json!({"title": "t", "choices": null});
    assert_eq!(
        question_digest(&bare),
        format!("{:x}", Sha256::digest("t\u{1f}\u{1f}"))
    );
}
