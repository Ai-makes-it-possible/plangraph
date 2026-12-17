# SPEC-RENDER-VALIDATES-THE-SET-AND-RENDERS-THREE-BRIEFS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S3 (SHA-256 84acacde171b9014d9b0e5a8fccbb38afa99f5080e88057b1c85e2979b37b79c)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 1db8f5c627c349b9ca5d9807425ecb84f46d93cb7a8e763dceb2e3c30bc418c4
tree SHA-256: b6951f5e16ea3f2012d59f0123c340299f7aee78e7d254463369ca0f30b32485
evidence_after_deploy: Attach blind baseline adjudication for all 15 specs and the matched four-week comparison, with resolved and justified-no-reuse counts, duplicate introductions and spec rework.

## Objective

Validate spec Reuse against the declared Git base and render the same validated packet for writers, reviewers and fix rounds.

## Decision sources

- MAP2 §1 maps S3 to this key. Plan §3.5 S3, §§4 and 7, and reviews r1–r3 B14/B15 settle the experiment and the false baseline. Start from main through S1, or stack on the pushed S1 (`DUP-GATES`) head under D-7251, to register the new commands and measure duplicate introductions from the same registry. The recorded main commit is the evidence floor. Record the actual predecessor SHA at dispatch. S1 provides `capabilities.toml` schema 1 and structured duplicate candidates.
- On a newly generated or Reuse-migrated set, require one `## Reuse` heading. The body is either one or more bullet rows each starting with an exact `path::qualified_symbol` followed by its role, or a single `No reuse` row naming the searched owner paths/symbol terms and a concrete reason. The type is exclusive. Normalize repository-relative paths and read a full commit and the committed tracked source, even if current checkout contents differ. Resolve precisely one definition using `pg-ctx` at that commit, filter by the exact path and `qualified_name` in the returned symbols, and refuse deleted files, unresolved/ambiguous symbols, mere text matches, import aliases as owners and mismatched pins. No-match justification is a separate machine result requiring design-review judgment on substance.
- Cherry-pick the scoped files from `b4857ed62` then `12fe9680b` found on both alpha lanes. They produce a spec from a named plan row and bind one rendered packet to three role briefs. Keep their row coverage and legacy `path / disposition / required / row IDs / label` tree checks. Add the current spec-creation skill's five-column tree format using an exact header discriminator, `path / disposition / budget / entry points / new or changed`: require one exact write path per card entry, a positive integer budget, nonempty entry-point description and status consistent with the declared base. Derive tested call coverage from explicit E/B/X rows. The skill and card remain the producers of the committed files. Extend `batch_spec_facts` so batch and standalone consume the same parsed Reuse when the set opts in, preserving current typed-facts digest rules and non-migrated archived packets. Historical specs in the baseline are scored as they were written. They are never upgraded by passing through a renderer.
- The 5/15 from R8 §4 counted a path or identifier, not resolved Reuse. First score the 15 tracked Markdown specs selected by byte-sorting paths at the R8 snapshot, then resolve their references using each spec's recorded commit, or the sample snapshot when absent, recording the fallback. Record separate counts for resolved, justified no-reuse, unresolved and unverifiable base. Freeze the sample commit from R8 plus the item and base IDs in the bundle manifest. Confirm the rule on `skills/plangraph-planning/references/task-contract.md` and the existing renderer's digest and tree checks in the off-main commit. Review r1's 90 percent suggestion is an experiment threshold only.
- Experiment: use four prospective weeks and the preceding four weeks, matched by risk tier, touched capability, effort band and comparable scope. Enroll eligible rendered items before results, count each keeper item once, and use at least 40 matched items in each window. S1 candidates and independently adjudicated pre/post diffs and findings supply confirmed duplicate introductions per 100 delivered items. The renderer supplies the Reuse outcomes for in-scope items. Keeper revision exports and validated findings supply any spec-driven correction rounds per 100 eligible items. Adopt the 90 percent target only if at least 90 percent of predeclared reuse-applicable items resolve, confirmed duplicates decline by at least 1 per 100, spec-driven correction rounds rise by at most 0 per 100, and no new accepted false symbol resolutions appear. Report justified no-reuse as its own share of all eligible items. Drop on harm or on a complete comparison missing benefit. Missing evidence, sparse pairs, unresolvable baseline, or an initial duplicate rate below the absolute benefit margin is inconclusive and cannot ratchet the target.

## State and ownership

The immutable plan bytes and Git base, committed spec/card/tree, and the launcher-supplied run values own their respective identities. Each render reads one set, validates the paired SHA-256 values, and emits all three bodies only on success. Use existing commit-keyed index cache ownership in `rust/pg-ctx/src/nav/mod.rs::build` and `navigate`. A stale cache retries with the intended base or returns an explicit unresolved/tool error. Preview and refusal do not update a keeper item or replace a brief. Experiment enrollment, exports and adjudication are coordinator-owned read-only data, replayed by argument as versioned JSONL plus a manifest containing window, per-file hashes, item/base/arm joins and enumerated outcomes. A crash leaves no partial role packet or experiment decision.

## Call paths

- E01. `plangraph spec start` reads a plan row and emits the same three-file contract as the spec skill. `plangraph spec render` validates once for writer, review and fix-round output. The batch caller `rust/plangraph-cli/src/batch_spec_facts.rs::render` reuses that validation for migrated sets. Retry a fix round against the carried base and actual artifact digests. Plan entry and run values are required where the transported packet expects them.
- E02. `plangraph spec reuse-trial --bundle DIR` replays the frozen baseline plus matched exports without changing gate admission. Return named adopt, drop or inconclusive with denominators and missing-data reasons. The operator/coordinator decides deployment.

## Reuse

Reuse `12fe9680b:rust/plangraph-cli/src/spec/render.rs::render`, `validate_scope`, `rows.rs::validate` and the earlier start command. Use the existing base `rust/plangraph-cli/src/batch_spec_facts.rs::render` and `rust/pg-ctx/src/nav/mod.rs::navigate` with `Pin` supplied from `build`. Use the card form validated by `src/plangraph/planner/card.py::load_cards_yaml` and retain the existing Rust structured parsing path from the renderer. Avoid a working-tree text search as a substitute for source resolution.

## Tests

- X01. E01, changed. cargo target spec_tools::reuse_resolves_only_unique_symbol_at_the_pinned_base. Asserts B01's true older-base owner with dirty tree and moved, renamed, missing or ambiguous controls.
- X02. E01, changed. cargo target spec_tools::justified_no_reuse_is_distinct_in_the_three_briefs. Asserts B01's distinct typed result and failure for empty, mixed or stale input.
- X03. E01, changed. cargo target spec_tools::start_and_render_validate_both_tree_formats. Asserts B01's hash refusal, write-set equality, entry/check links and one identical item packet in all three role bodies.
- X04. E02, changed. cargo target spec_tools::reuse_trial_rescores_sample_and_rejects_rework_regression. Asserts B02's 15 distinct baseline rows, no inherited 5/15 numerator, correct denominators and keep/drop/inconclusive results.

## Non-goals

Do not change review votes or seat launch. Do not make 90 percent a gate, blanket-migrate old specs, or infer reusability from name resemblance.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | Typed Reuse resolves at base or records a justified alternative and appears consistently in the three validated briefs. | X01 X02 X03 |
| B02 | E02 | Baseline and matched data replay to the declared decision rule and never count unavailable evidence as success. | X04 |

Run the card command and demonstrate the new assertions fail on the base. Maintain mapped docs and existing batch-facts expectations in the same change.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test spec_tools && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib batch_spec_facts
```

Ship with: none (S1 supplies the registry first and the S4 trial uses a different entry point).
