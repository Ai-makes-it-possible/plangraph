# RULES-LOOSENED-PORTED-MEANS-PYTHON-DELETED

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:RULES-LOOSENED-PORTED-MEANS-PYTHON-DELETED`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `76969cad96f7a8659e1a6016a04e9348a49032b493ba9dfb843f65a6fd4d8fd2`
- tree SHA-256. `0cb9cfa4d0cbe6f24a5a280bdfee3dc6b030e801b9d81bb566c158c2896d4c05`
- evidence_after_deploy. Publish comparable weekly tracked Python source counts and the first observed week-over-week trend. Confirm the protected required job exercises planted port, lint, type and docs violations.

## Objective

Enforce deletion on completed Python ports, track migration by source lines, and check changed Python and documentation through existing CI gates.

## Decision sources

EXT-REVIEW point 5 is the supplied order. D-7207 freezes Python and D-7358 permits at most ten changed Python lines only to unblock a merge. `rust/pg-policy/src/python_ports.rs::check` already enforces port ownership and deletion from structured trailers. `rust/pg-policy/src/line_policy.rs::check` owns language and bridge constraints. `rust/worker-core/src/writer_docs_map.rs::evaluate_range` applies existing documentation mappings. `.github/workflows/tests.yml:353` and `:353` identify the existing required docs-check invocation. Resolve remaining coverage before changing existing enforcement.

## State and ownership

Evaluate against sealed base/head from existing gates and tracked paths only. Check remaining original/import/test references through existing port policy. Compute the migration trend from tracked source under `src/plangraph` at pinned weekly revisions. Scan changed surviving Python files with the approved Ruff and type checker configurations and report tool availability and individual failures. Evaluate documentation scope and line-length policy centrally, using versioned exemptions only after the owner fixes the cap and its scope.

## Call paths

Use the current Rust policy gate and the existing CI docs/policy hooks. Integrate the docs-line and docs-map boundary into the existing checker. Where the current jobs cannot provide approved lint binaries hermetically, park live Python lint/type enforcement until the owner selects a compatible prerequisite. Extend the existing `plangraph five-numbers` dispatch at `rust/plangraph-cli/src/main.rs:382` through `rust/plangraph-cli/src/throughput/weekly.rs::run` for tracked source lines. Add the pinned revision and a reproducible counting command.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Reuse `rust/pg-policy/src/python_ports.rs::check` at the policy entry point, keeping its private `check_port` within the port module. Use the existing `rust/pg-policy/tests/python_ports.rs` cases, and `rust/worker-core/src/changelog_docs.rs::check` for the docs gate. Keep one Python port authority.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `port_gate_rejects_live_original_and_importers` | `rust/pg-policy/tests/python_ports.rs` | changed |
| `policy_checks_changed_python_with_both_tools` | `rust/pg-policy/tests/python_quality.rs` | new |
| `docs_policy_caps_lines_and_limits_required_mapping` | `rust/pg-policy/tests/changelog_docs.rs` | changed |
| `weekly_python_source_count_uses_pinned_tree` | `rust/plangraph-cli/tests/python_source_trend.rs` | new |

Via the existing compiled CI entry, `port_gate_rejects_live_original_and_importers` verifies existing enforcement plus any discovered bypass and succeeds for a clean deletion. `policy_checks_changed_python_with_both_tools` covers lint, type errors, deleted files, tool failure and unchanged files. `docs_policy_caps_lines_and_limits_required_mapping` plants an over-cap line and a user-facing mapping regression. `weekly_python_source_count_uses_pinned_tree` covers removed lines. The base lacks the complete lint/type, cap and trend behavior.

## Non-goals

Keep workflow files and Python code untouched in this proposed Rust policy slice. Any CI provisioning or policy authority change outside the existing hooks belongs to an approved follow-up.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test python_quality && cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test python_ports && cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test changelog_docs && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test python_source_trend`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which type checker, Ruff configuration, and hermetic executable supply are approved? Choose tools already provisioned by the required job or approve a separate prerequisite. Default proposed is choose a pinned approved tool pair before recording enforcement as live.
- Which user-facing docs need must-touch, and which line cap or structured exceptions apply? Use a versioned owner-authored list with the existing checker or keep current scope pending policy. Default proposed is preserve existing scope pending owner approval.
