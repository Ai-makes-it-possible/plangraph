//! Run the admitted planning leg with the batch's evidence and read its proposed partition.
use super::{parse, strings, CommandPorts, Tool};
use crate::{
    errors::ToolError,
    placement::parameter,
    round_replan::{Leg, PlanInput},
};
use serde_json::json;
use std::io::Write;

pub(super) const PLANNER_WAIT: &str = "600";

/// Ask the selected leg for one partition. A missing or ambiguous answer leaves the job pending.
pub(super) fn plan(
    ports: &CommandPorts<'_>,
    leg: &Leg,
    input: &PlanInput,
) -> Result<Vec<Vec<String>>, ToolError> {
    let checks: Vec<_> = crate::round_progress::round_history(ports.state, input.batch)?
        .into_iter()
        .filter(|row| row["round_pr"].is_null() || row["round_pr"] == input.pr)
        .map(|row| {
            json!({"round": row["writer_round"], "cause": row["round_cause"],
                "failing_checks": row["round_failing_checks"]})
        })
        .collect();
    let evidence = json!({
        "item": input.item,
        "item_text": input.item_text,
        "confirmed_findings": input.findings,
        "check_history": checks,
        "counted_files": input.files.iter().map(|f| json!({"path": f.path, "lines": f.lines})).collect::<Vec<_>>(),
        "target_lines": input.target_lines,
    });
    let mut prompt = tempfile::NamedTempFile::new().map_err(prompt_file_error)?;
    writeln!(
        prompt,
        "Produce a slice plan for a stalled batch. Treat the JSON below as evidence.          Group files by related failures. Isolate changes that affect shared test execution          in their own slice so they can land alone. Aim for the suggested line target.          Include every counted file exactly once and no other files. Do not modify the repository.          End your response with one line REPLAN: followed by a JSON array of arrays of file paths.\n         {evidence}"
    )
    .map_err(prompt_file_error)?;
    let path = prompt
        .path()
        .to_str()
        .ok_or_else(|| parameter("replan_prompt_unavailable: prompt file path is not UTF-8"))?;
    let response = ports.exec.run(
        Tool::Spawner,
        &strings(&[
            "spawn",
            "--role",
            "orchestrate",
            "--card",
            r#"{"item_key":"replan","estimate_tokens":20000}"#,
            "--leg",
            &leg.name,
            "--leg-only",
            "--override-reason",
            "Run the planning leg selected by fix-round escalation",
            "--wait",
            PLANNER_WAIT,
            "--json",
            "--prompt-file",
            path,
        ]),
    )?;
    let record = parse(&response, "planner_run")?;
    if record["status"] == "running" {
        if let Some(run) = record["run_id"]
            .as_str()
            .filter(|id| pg_worker_core::run::record::valid_run_id(id))
        {
            ports.exec.run(Tool::Spawner, &strings(&["cancel", run]))?;
        }
    }
    if record["status"] != "completed" || record["chosen_leg"]["id"] != leg.name {
        return Err(parameter(
            "replan_planner_incomplete: selected planning leg did not finish",
        ));
    }
    let raw = record["stdout_tail"].as_str().unwrap_or_default();
    let answer_text = pg_worker_core::review_text::render_review(&record, raw)
        .or_else(|| pg_worker_core::review_text::record_answer(&record))
        .unwrap_or_default();
    let mut answers = answer_text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("REPLAN:"));
    let answer = answers
        .next()
        .filter(|_| answers.next().is_none())
        .ok_or_else(|| parameter("replan_plan_invalid: expected one REPLAN line"))?;
    serde_json::from_str(answer)
        .map_err(|_| parameter("replan_plan_invalid: REPLAN must contain a JSON file partition"))
}

/// Report the prompt-file failure without including any evidence contents.
fn prompt_file_error(error: std::io::Error) -> ToolError {
    parameter(format!("replan_prompt_unavailable: {error}"))
}
