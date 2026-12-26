//! Submit one dependency operation through the authenticated profile.
use super::{client_verb, router_write, SiteConfig};
use crate::router_batch::decision_id;
use serde_json::json;
use std::path::Path;

/// The server decides whether the profile's authenticated principal can change the edge.
pub(in crate::site) fn dependency(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    args: &[String],
) -> Option<Result<i32, String>> {
    let [verb, rest @ ..] = client_verb(args).0 else {
        return None;
    };
    let op = match verb.as_str() {
        "add-dep" => "add_dep",
        "remove-dep" => "remove_dep",
        _ => return None,
    };
    let usage = || format!("usage: plangraph keeper --as ROLE {verb} KEY DEP --decision D-ID");
    if rest == ["--help"] || rest == ["-h"] {
        println!("{}", usage());
        return Some(Ok(0));
    }
    let [key, dep, flag, decision] = rest else {
        return Some(Err(usage()));
    };
    if flag != "--decision"
        || !decision_id(decision)
        || [key, dep]
            .iter()
            .any(|name| name.is_empty() || name.starts_with('-'))
    {
        return Some(Err(usage()));
    }
    Some(router_write::send(
        home,
        cfg,
        role,
        "apply_ops",
        json!({"batch_ref":decision,"ops":[{"op":op,"key":key,"dep":dep}]}),
    ))
}
