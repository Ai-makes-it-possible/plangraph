# DUP-GATES

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S1 (SHA-256 84acacde171b9014d9b0e5a8fccbb38afa99f5080e88057b1c85e2979b37b79c)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: c92ae629164670d8d554da4c873a4e986a8a44cce86da51726ef704c23ce13ef
tree SHA-256: 7d0a9e41a0bf834b1e49262aef3c857d4d213b7e469d19dbda60cde2eaddb0e4
evidence_after_deploy: Attach matching CI and installed-hook diagnostics for the same synthetic commits, the migration reconciliation report and the four ownership and retirement rows.

## Objective

Enforce one committed capability registry for entry points and named implementations in CI and pre-push.

## Decision sources

- Start from main at the recorded commit. MAP2 §1 maps S1 to this key and §2 folds the capability gate self-check and call-site inventory into it. Plan §3.5 S1, §7 and review r1 B13 govern scope. D-7247 authorizes gate edits and D-7250 covers the one Python call into Rust. Both are in `tools/new_code_decisions_index.txt` at base. Read the accepted decision IDs and the mapped keeper digest before dispatch.
- Use the keyed `[capability.<id>]` model from `a9d90785f:rust/pg-policy/src/capabilities_map.rs::Catalog`. Schema 1 requires purpose, documentation, one owner reference, language and status. Typed fields hold entry-point IDs, internal symbol selectors, approved alternates and retired paths. Preserve the discovery tool sources from `7ec3eb6e8:capabilities.toml` in a typed MCP source table. Preserve command documentation from `a1a33f640:capabilities.toml` as entry-point documentation overrides with the original anchors. Store debt by exact path and symbol or exact normalized definition fingerprint with accountable role, keeper item, retirement date and rationale. Keep these records in the same TOML. Reject unknown schema versions and ambiguous duplicate ownership.
- Reconcile source rows by capability ID and entry-point identity. Adapt the array entries and discovery from `7ec3eb6e8` and its parent `b77353405` only for paths present at the pinned base. Retain all live command docs present on either alpha snapshot, including entries introduced after the seed commits if their paths exist on the new base. Require an imported, retired, or deferred disposition for each source row in the replay report. An obsolete entry must cite the base Git tree or the later owning item. Do not copy the CLI checker, replace the registry with the command-doc format, or import the legacy separate baseline file.
- Match registered syntax primitives inside definitions independently of function name and visibility. For the verdict marker capability recognize structured code using the canonical verdict labels and accepted/rejected vocabulary together with the marker-reading operation. Use the existing off-main token selector and normalized-body checks. Bare words, comments, strings used only as diagnostics, calls to the owner, and distinct policies that validate already-parsed results do not define the grammar. Reject an added or changed independent implementation when it matches a registered selector or a normalized body copy. An adapter delegates to the owner, holds no local parser, and names real caller parity. Broad clone or name resemblance stays advisory (R8 §7 and plan review r1).
- Define initial audit rows: review marker parsing under worker-core, keeper disposition by 2027-03-31, inventory A02/A10/A13/A17/A21/A24 from ENTRY; keep receipt binding/approval policies A03, A28, B04/B05 separate. Run-record enumeration and decoding under the spawner runtime, disposition by 2027-03-31, with `records.rs::run_record_paths` and `read_record_file` versus `run_records.py::RunRecordCache`. Cargo lock primitive under worker-core, by 2027-04-30, `cargo_cache.rs::lease_lock_path` and lease wrappers versus `host_ready.py::_cargo_lease_for`. Claude init stream witness under spawner runtime, by 2027-04-30, `review_retry.rs::witness` versus `served_telemetry.py::_claude_stream_model`. Deadlines are proposed initial triage dates. Existing semantic differences and remaining callers belong in the debt rationale. Each grandfathered row can shrink on ordinary change. A new exemption, expanded selector scope for an exception, or extension of its due date requires base-backed decision evidence. Report overdue rows independently of whether that delta adds a duplicate.
- Independent confirmation for R8: inspect the base symbols and their callers cited above alongside ENTRY A02/A10/A13/A17/A21/A24 and C04. The first artifact parser and the commit-bound join validate different things. Design review compares both source sets and checks the four classifications before adoption (§9 and review r4).

## State and ownership

The committed Git tree owns the registry. Read the base and proposed tree by immutable commits with replace objects disabled. Protected base policy authorizes exclusions. Git owns all revision and source content. Scan read-only, with stable sorting and bounded Git/parse errors that refuse. Hook/CI own temporary trusted build or data workspaces and clean them on any exit. A crash leaves no registration, ref change, or released approval. On a base predating schema 1, use the reviewed activation candidate only in the existing protected rollout under D-7247. Once activated, removal or corruption of the head registry refuses and a missing trusted binary is an error.

## Call paths

- E01. CI `new-code-lang` and the installed pre-push hook run the same `pg-policy --capabilities --base REV --head REV` on committed inputs. Keep the existing required CI job and language/trailer checks. After activation CI builds or selects the policy from the protected base, with candidate Git objects supplied as data. For hooks extend `tools/hooks/pre-push::commit_gate` before the lane shortcut, replacing its trailer subprocess with one Rust call under D-7250. The installed `plangraph push-commit-policy` runs the capability check and existing trusted trailer checker, returning their output and failure. Resolve `pg-policy` against the same installed trusted bin directory, never the pushed worktree. Test lane, train, and ordinary refs, supplied ref tuples, and no-op/deletion handling as already admitted by the hook. Preview reruns against the same supplied revisions and performs no effects.

## Reuse

- Adapt `a9d90785f:rust/pg-policy/src/capabilities.rs::check_capabilities` and its map, syntax and tree modules by cherry-picking with conflict resolution. Port only entry discovery and row migration from the inventory lane (`7ec3eb6e8^:rust/plangraph-cli/src/capabilities_discover.rs::discover` and the seeded rows in `7ec3eb6e8`). Read command docs from the alpha snapshot as import input. Reuse `rust/pg-policy/src/main.rs::run` for range resolution and `tools/ci_commit_gate.py` for trailers, preserving its old arguments and hook output. Preserve the committed-head fixture design in `a9d90785f:rust/pg-policy/tests/capabilities_gate.rs`. All cherry-pick imports are limited to the card scope and bring over changed expectations as Rust tests.

## Tests

- X01. E01, changed. cargo target capabilities_gate::private_renamed_verdict_parser_is_refused. Asserts B01's refusal for a changed helper that did not copy the original name or body exactly.
- X02. E01, changed. cargo target capabilities_gate::delegating_adapter_and_distinct_receipt_policy_pass. Asserts B01's admission for forwarding and distinct validator controls.
- X03. E01, changed. cargo target capabilities_gate::registry_migration_accounts_for_all_sources_and_four_debts. Asserts B01's one-to-one inventory and owners, retirement dates, shrinking debt and self-registration.
- X04. E01, changed. cargo target capability_push::trusted_hook_and_ci_have_the_same_committed_range_result. Asserts B01's same fixture result for hook lane/train/topic ranges and CI, ignoring dirty files and refusing candidate policy substitution.
- X05. E01, changed. cargo target ci_workflow_rules::capability_check_is_required_and_base_owned. Asserts B01's actual workflow wiring and preserved job dependencies.

## Non-goals

Parser replacement, vote or approval semantics, seat admission, general clone lint, language authorization changes and Python-twin retirement beyond existing declared retirements belong to other items. ENTRY IDs above are inventory references only.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | CI and installed pre-push refuse new duplicate implementations and list owned legacy overlaps from one committed catalog. | X01 X02 X03 X04 X05 |

The card command runs the named Rust targets. All new behavior fixtures must fail on the base. Record `Gate-Edit: D-7247` and `Python-Edit: D-7250` with reasons on applicable commits. Scope and mapped docs are the companion tree.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test capabilities_gate && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test capability_push --test ci_workflow_rules
```

Ship with: none (S2 requires S1's deployed registry and S3 registers against the resulting schema).
