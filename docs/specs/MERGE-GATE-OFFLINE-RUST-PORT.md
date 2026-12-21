# MERGE-GATE-OFFLINE-RUST-PORT

plan_source: sb26-1105 item digest from attended-impl-1104 on pipeline-plan-1103's order, D-7207 and SEAT-VERDICT-RECORD-IN-RUST Q3 option A
base commit: `deb5b62c8`
card SHA-256: `81194496f7e70f9477feacf9b4c6300d1ce98275452f056abd000b67a6f5e673`
tree SHA-256: `10f4400f9b1074dc508db0279dd4baa764bfe85df4aa96507b1795eceb74f672`
evidence_after_deploy: Installed Rust CLI and Python baseline decision match on the same recorded, sanitized facts and policy revision, including stdout, stderr and exit status.

## Objective

Port the read-only shadow merge decision to Rust with the existing contract, migrate its callers and remove its Python implementation and tests.

## Decision sources

- `CONTRIBUTING.md:599` describes the shadow contract. `tools/merge_gate_core.py::_decide` governs executable parity when prose is imprecise. D-7207 freezes Python. This implements the separate port in [SEAT-VERDICT-RECORD-IN-RUST Q3](SEAT-VERDICT-RECORD-IN-RUST.md#open-questions), which owns subsequent removal of the seat tools.
- `tools/merge_gate.py::main` takes one positional UTF-8 facts file. Preserve exactly one stdout line, `GO <sha>` with exit 0 or `REFUSE <code> <detail>` with exit 1 and empty stderr. Invalid arguments, unusable files, invalid JSON, deep nesting, duplicate keys at any depth and unexpected processing failures produce the existing safe generic refusal. Preserve output validation, including printable single-line detail and a GO SHA matching both facts fields.
- `tools/merge_gate_core.py:14` defines the exact facts, CI and seat field sets and refusal codes. Check object structure at its legacy stage. Duplicate JSON keys precede decision logic. Missing or extra fields and wrong types must preserve their stage-specific refusal, even when a later fact is also invalid. Preserve boolean identity, strict string, Unicode line/whitespace and printability behavior, UNKNOWN handling, canonical head syntax and unique records.
- In `tools/merge_gate_core.py::_decide` first refusal wins in this order: invalid facts schema, head, CI record shape, red current completed check, incomplete or unbound CI, missing seat shape, pinning, family, findings, accepting seat coverage, changed paths, tier, PLAN key, preflight, stale green. Keep existing reason codes and details byte for byte. Every required job must finish successfully on the exact head, while an unrequired completed skip is green. A current completed red check wins over pending or stale checks after the CI record shape is validated. Every supplied seat must be independent and accepting. Allow at most one LOW finding per seat, require unique seat and writer families, and preserve the one-family floor. Evidence paths are literal and both sides of rename and deletion ranges remain the collector's responsibility.
- Local policy comes from `rust/plangraph-cli/src/ci_select/gate.rs:11` (always jobs), `rust/plangraph-cli/src/ci_select/selection.rs::select` and `rust/plangraph-cli/src/ci_select/preflight.rs::{shadow_required_policy,merge_path_policy}`. Select on the union of literal and conservatively normalized paths; keep the legacy empty input to the selector when the paths cannot be normalized. Require the local floor in addition to collector-supplied check names. Match the two authoritative tables at `tools/ci_commit_gate.py:81` and `:99` plus the Rust supplemental expression using normalized paths and legacy full-string matching. Malformed or missing door authority yields `gate_path` after earlier checks. Invalid required-job policy yields the existing CI refusal. The base CI policy in `rust/plangraph-cli/src/ci_select/facts.rs:299` supersedes the older `readme-clean` description at `CONTRIBUTING.md:648` for this offline floor. Correct the description with the cutover. The collector can still require that job.
- `tools/seat_verdict.py::parse_verdict` and `::coverage` govern offline compatibility, including last eligible verdict line, blocked quotations/templates, accepted wording, LOW-only qualifiers and canonical families from line 50. The managed run classifier in `rust/worker-core/src/review_text.rs::completed_seat_verdict` requires a completed run. Its semantics and the later bound-seat finding policy apply at their own entry points. An offline decision supplies no review credit.

## State and ownership

The CLI reads the facts once. The pure decision receives facts and an immutable local-policy projection, issues a typed result, and performs zero file, environment, clock, Git, subprocess, network or Keeper operations. It creates no locks, receipts, writes or recovery state. Any input or policy failure yields the corresponding refusal with static safe text. The collector remains responsible for freshness, completeness and evidence provenance. `CONTRIBUTING.md:658` limits the decision to a local floor. Live required contexts may be stricter.

## Call paths

Register the default command from Q1 in `rust/plangraph-cli/src/ci_select/mod.rs::run` before general CI dispatch, so malformed invocations retain shadow-gate output. `rust/plangraph-cli/src/main.rs:92` already calls that dispatcher. The installed binary is already declared at `deploy/manifest.toml:390`. Resolve the docs-map fragments for the exact new test and utility paths listed in the tree. Preserve `plangraph ci data merge-path-policy` at `rust/plangraph-cli/src/ci_select/facts.rs:352` and delegate both boundaries to the same pure floor calculation.

The base caller inventory is the documented command at `CONTRIBUTING.md:601`, `tools/merge_gate.py:8` and the Rust adapter tests at `rust/plangraph-cli/tests/docsmap_policy_adapters.rs:30` and `:123`. Replace those two test invocations with native equivalents. Keep the independent preflight adapter test at line 88. Remove the retired Python entry, core, two suites and shared test support as whole-file deletions, and remove both retired allowlist entries. A base-wide search for the names finds historical protected-path references in `src/plangraph/config/improve_protected_paths.json:2` and a separate train-model test name. Neither invokes this command. Preserve historical path classification for old and deletion ranges. Repeat the caller/import search immediately before cutover and require zero active legacy calls.

## Reuse

- Keep the policy evaluation inside the existing `ci_select` module so it can call the sibling functions with their current visibility. Generalize `shadow_required_policy` internally to share a typed calculation with its JSON adapter.
- Under Q2 option A, share a pure Rust reader for the literal door tables in worker-core. Extract the parsing seam of `rust/pg-spawnd/src/brief_gate_paths.rs::parse` there, keeping its caller-facing parse/read wrappers and existing checkout-local brief behavior. The offline CLI supplies the unmodified authority as a release input. Check both tables independently, including empty, missing, malformed, duplicate-normalized patterns and root exceptions. Preserve Python fnmatch behavior for the admitted syntax, including character classes and slash crossing. Keep the legacy tests of the writer-brief reader at their entry point.
- Put the reusable offline seat parser, canonical offline family admission and coverage in worker-core. Reuse compatible token or unquoted-line handling from `rust/worker-core/src/review_split.rs::unquoted_lines` only where the compatibility cases agree. Keep any legacy parsing differences explicit. Export these pure functions for the future native historical verifier so it can reuse them without importing the CLI. Managed checked evidence uses its own provenance checks.
- Follow the fragment naming rule in `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Tree rows with `docs-map.d/<fragment>.map` name the source pattern to expand before dispatch. Remove retired files from the unmapped inventory only if present. New CI gate sources already match the CI docs mapping.

## Tests

Each ID is a Rust assertion at the file and status shown. Capture expected source outputs from the pinned Python implementation before deleting it. Port every parameter and assertion in `tests/test_merge_gate.py` and `tests/test_merge_gate_fail_closed.py`, including the no-effects controls in `tests/_merge_gate_support.py`. Keep these historical tests as inventory references.

| ID | Rust test and path | Status | Production assertion |
| --- | --- | --- | --- |
| E1 | `offline_gate_matches_recorded_decision` in `rust/plangraph-cli/tests/merge_gate.rs` | new | Run the installed CI command against the recorded parity fixture. Check byte-for-byte stdout, empty stderr, exit and unchanged facts. Add both GO and REFUSE controls. |
| B1 | `offline_gate_preserves_refusal_order_and_codes` in `rust/plangraph-cli/tests/merge_gate.rs` | new | Run the real CLI across the former semantic matrix, including competing errors, required and optional checks, stale heads, mixed valid and invalid seats, path aliases, old rename and delete sides, and main overlap. Pin every refusal detail. |
| B2 | `offline_gate_rejects_invalid_wire_input_on_one_line` in `rust/plangraph-cli/tests/merge_gate.rs` | new | Exercise missing or extra arguments, missing and non-UTF-8 files, wrong shapes and types, duplicate keys at every object depth, trailing or deep JSON, and safe one-line failures. |
| B3 | `offline_gate_uses_live_local_policy_and_stays_pure` in `rust/plangraph-cli/src/ci_select/merge_gate/tests.rs` | new | Drive the actual core and policy builder with valid, missing and malformed policy inputs. Exercise invalid parser/coverage/result dependencies as typed failures and test output validation. Keep the isolated no-effects oracle and test a valid policy change shifts the decision without changing its logic. |
| X1 | `shadow_gate_import_stays_offline_and_missing_policy_refuses` in `rust/plangraph-cli/tests/docsmap_policy_adapters.rs` | changed | Invoke the native command with no Python on PATH in an empty nonrepo cwd. Assert ordinary fixture results with built matching policy and safe refusal on malformed input. The missing-policy branch moves into B3, which can inject unavailable policy. |
| X2 | `shadow_policy_requires_protected_review_for_fragment_paths` in `rust/plangraph-cli/tests/docsmap_policy_adapters.rs` | changed | Exercise the installed command on legacy and fragment docs-map paths and an unprotected control. The CI/data adapter retains its existing wire. |
| X3 | `offline_coverage_and_verdict_match_legacy_profiles` in `rust/worker-core/src/offline_seat/tests.rs` | new | Test the exported pure compatibility functions across the former parser/coverage cases, including final line precedence, examples, indentation, punctuation, known families, writer collision and coverage floors. |
| X4 | `offline_gate_reads_both_door_tables_with_legacy_globs` in `rust/worker-core/src/gate_path_tables/tests.rs` | new | Drive the shared table reader on real source and mutated copies. Preserve independent table effects and legacy malformed tables, duplicate normalization, character classes, wildcard and root-glob cases. |

## Non-goals

Scope ends at the offline decision. Live branch protection, merging, GO-row writes, Keeper posting, changing verdict admission and deletion of the seat tools belong to other items.

## Acceptance

Run the card's Rust checks and compare the saved baseline with the installed binary at matching policy. The recorded fixture identifies the base revision, facts provenance and expected line and exit. Verify the installed binary needs only the facts file and release policy, and trace no Python process. Search active callers and imports after the two files and their Python tests are deleted. Land the reviewed PR on main with green CI and attach the comparison after deployment. Both this item and the predecessor doors gate GOAL-SEAT-VERDICT-PREREQS and the later seat-tool cutover. Serialize the shared capability and docs-map inventory edits with the sibling lane.

## Open questions

- Q1. Which installed command should operator callers use? **Default A:** `plangraph ci merge-gate FACTS` under the existing CI group, as scoped here. **B:** top-level `plangraph merge-gate FACTS`, with the corresponding top-level dispatcher and card scope updated before dispatch.
- Q2. How should the offline command acquire the authoritative door tables? **Default A:** embed the reviewed literal source from the matching release and parse it in Rust. Keep the installed release and compared policy revision paired. **B:** land a shared native policy-data migration first and have both commit gate and offline checker consume it. B requires a separate approved freeze-compatible cutover and card. Neither choice authorizes changing the path policy.
