//! Prepare one seat from the pinned evidence without passing the whole manifest to the adapter.
use crate::{
    errors::ToolError, launch::PreparedLaunch, placement::Args, review_part_scope::PartDispatch,
    runs::Runs,
};
use serde_json::{json, Value};
use std::path::Path;

/// Pin the child card to its manifest before preparing and starting the assigned seat.
#[allow(clippy::too_many_arguments)]
pub(super) fn start<L: Into<PreparedLaunch>>(
    runs: &Runs,
    state: &Path,
    mut child: Args,
    host: &str,
    role: &Value,
    route: &Value,
    leg: &Value,
    cwd: &Path,
    dry: bool,
    id: &str,
    job: &str,
    part: &PartDispatch<'_>,
    launch: &mut impl FnMut(&Path, &mut Value) -> Result<L, ToolError>,
) -> Result<Value, ToolError> {
    child.insert("no_fallthrough".into(), json!(true));
    let reference = &mut child["card"]["diff_ref"];
    let paths = &part.manifest.parts[part.index].paths;
    if paths.is_empty() {
        if let Some(reference) = reference.as_object_mut() {
            reference.remove("paths");
        }
    } else {
        reference["paths"] = json!(paths);
    }
    if reference["repo_id"].is_string() {
        reference["base_sha"] = json!(part.manifest.base);
        reference["head_sha"] = json!(part.manifest.head);
    } else {
        reference["base"] = json!(part.manifest.base);
        reference["head"] = json!(part.manifest.head);
    }
    let mut request = json!({
            "run_id":id, "job_id":job, "role":role, "dry_run":dry, "leg":leg,
            "writer_families":child.get("writer_families").cloned().unwrap_or(json!([])),
            "review_of":child.get("review_of"), "prompt":child["prompt"],
            "card":child["card"], "cwd":cwd, "state":state, "defer_inline_diff":true
    });
    let mut launch = launch(state, &mut request)?.into();
    let dispatch = crate::prompt::prepare_part_launch(&child, leg, &mut launch.spec, dry)?;
    crate::launch::verify_review_head(&request, dispatch.as_ref())?;
    child.insert("writer_families".into(), request["writer_families"].clone());
    runs.start_prepared(
        state,
        &child,
        host,
        role,
        route,
        leg,
        id,
        job,
        launch,
        dispatch.as_ref(),
        &json!({}),
        dry,
        Some(part),
    )
}
