# Plangraph review fit

- Use `src/plangraph/review/review_brief.md` with `plangraph review`. The acceptance
  gate requires an opened repository path. Use LSP or `pg-ctx nav <symbol|path|key>`
  in Codex and agy. Use grep for text that is not a symbol. Apply the 400-line limit.
- Replay a fails-at-base note using its quoted pytest node IDs in the scrubbed
  environment from `skills/batch-writer/SKILL.md` step 4. Run authorized tests for
  touched crates in the shared cargo target. The full suite is the pipeline's job.
- Check each regression's `Class-Search:` with `pg-policy --class-search FIX_SHA`.
- Require split review for an assigned part or a head over about 400 changed lines
  or 12 files. Use `VERDICT: PASS` for a clear merge
  delta when the prompt asks for it, and `VERDICT: REQUEST_CHANGES` when blocked.
- The driver sends missing evidence to the writer, who reports a BLOCKED line when
  the orchestrator owns the evidence. Follow the train rule for any open MED follow-up.
