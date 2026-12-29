# Plangraph review fit

- Use `src/plangraph/review/review_brief.md` with `plangraph review`. The acceptance
  gate requires an opened repository path. Use LSP or `pg-ctx nav <symbol|path|key>`
  in Codex and agy. Use grep for text that is not a symbol. Apply the 400-line limit.
- Replay a fails-at-base note using its quoted pytest node IDs in the scrubbed
  environment described by the batch writer's pre-commit procedure. Run authorized tests for
  touched crates in the shared cargo target. The full suite is the pipeline's job.
- Use [test coverage](../../test-coverage/SKILL.md) to verify affected checks.
- Check each regression's `Class-Search:` with `pg-policy --class-search FIX_SHA`.
- Use the spawner's part assignments when it splits a review. Use `VERDICT: PASS` for a clear merge
  delta when the prompt asks for it, and `VERDICT: REQUEST_CHANGES` when blocked.
- The driver sends missing evidence to the writer, who reports a BLOCKED line when
  the orchestrator owns the evidence.
- When the head changes a gate path (`GATE_PATHS` of `tools/ci_commit_gate.py`) or loses or
  renames a Rust test, and you found that no check became weaker, give one line
  `NO-CHECK-WEAKENED: <every such path and test name, space separated>`. The land queue needs it.
  When a gate path is the planned addition of a named item and lets through only that addition,
  you may give `PLANNED-ADDITION: plangraph:<ITEM> <every such path>` instead for those paths.
