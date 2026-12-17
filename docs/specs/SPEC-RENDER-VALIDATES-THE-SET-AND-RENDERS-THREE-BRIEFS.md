# SPEC-RENDER-VALIDATES-THE-SET-AND-RENDERS-THREE-BRIEFS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S3 through line 496 (SHA-256 5b0bc341072b9a73a99c78abcc37daceb8aa27beb9012dcd6d4b89cc8369ce4d)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 15883c96eb0c1f43c5683325626f697351e785060879c29ac462fe6842861c23
tree SHA-256: b2582851276b52bd2d2f194a10c3aeccaab8683764397a3b4ce54909778b933c
evidence_after_deploy: Attach blind baseline adjudication for all 15 specs and the matched four-week comparison, with resolved and justified-no-reuse counts, duplicate introductions and spec rework.

## Objective

Validate spec Reuse against the declared Git base and render the same validated packet for writers, reviewers and fix rounds.

## Decision sources

- MAP2 §1 maps S3 to this key. Plan §3.5 S3, §§4 and 7, and reviews r1–r3 B14/B15 settle the experiment and the false baseline. Start on green main with S4 under D-ab, using the recorded commit as the evidence floor and retaining the common `PIPELINE-REVIEW-SLOT-BOOTSTRAP` dispatch prerequisite. Before seating, the planning owner reconciles the S3 `DUP-GATES` edge in the keeper batch with plan §7. The S1 data is optional to the trial and supplies no build or dispatch input. S3 owns shared CLI registration in `main.rs` and `lib.rs`, the shared `.docs-map` update, and the duplicate adjudication reader. S4 owns the navigation subcommand in the existing evidence dispatcher. S1 owns later catalog migration and registers both sets of commands from live dispatch during its activation. S3 requires no S1 exports. The imported checker emits diagnostics at `a9d90785f:rust/pg-policy/src/capabilities.rs:233–235`.
- For a newly generated or deliberately migrated set, require one `## Reuse` heading. The body is one or more bullet rows each starting with an exact `path::qualified_symbol` followed by its role, or one `No reuse` row naming searched owner paths/symbol terms and a concrete reason. The alternatives are exclusive. Normalize repository-relative paths and read a full commit and committed tracked source, even with a dirty checkout. Resolve precisely one definition using `pg-ctx` at that commit, filter by exact path and `qualified_name` in the returned symbols, and refuse deleted files, unresolved or ambiguous symbols, mere text matches, import aliases as owners and mismatched pins. No-match justification is a distinct machine result for design-review judgment on substance.
- Cherry-pick the scoped files from `b4857ed62` then `12fe9680b` found on both alpha lanes. Their legacy reader uses dash-and-dot metadata and unpadded IDs (`12fe9680b:rust/plangraph-cli/src/spec/render.rs:100–109` and `12fe9680b:rust/plangraph-cli/src/spec/rows.rs:126–133`). New `spec start` output and opted-in migrations carry the exact pre-heading marker `spec_format: reuse-v1` once. Require colon metadata keys `plan_source:`, `base commit:`, `card SHA-256:`, `tree SHA-256:` and `evidence_after_deploy:` in that grammar, each exactly once. Use E/B/X plus exactly two decimal digits from 01 through 99, unique by type, and check references against the exact IDs. Reject mixed headers, mixed ID grammar, duplicate markers and unknown format markers. On unmarked archival sets preserve the existing typed-facts marker and old structures byte-for-byte, and render old explicit standalone packets with the legacy dash-and-dot header and legacy IDs. For a deliberate migration copy and review the entire set, emit the marker, convert all metadata and links together, and recalculate both digests. A colon alone, a legacy typed-facts marker or a tree header alone cannot opt in.
- Support both exact tab-delimited tree headings in standalone and migrated batch validation. The legacy `path / disposition / required / row IDs / label` header keeps its row ID validation, with references in the matching packet grammar. The modern `path / disposition / budget / entry points / new or changed` header requires one exact write path per card entry, a positive integer budget, nonempty entry-point description and status consistent with the declared base. The explicit E/B/X rows supply call coverage. The spec skill and `spec start` are the producers. Keep digest and typed-facts behavior for archived packets. Historical specs in the baseline are scored as written.
- The planner owns the `spec start` plan-row YAML export and supplies format version 1, source revision/digest, key, title, files and checks plus `reuse`. It is a discriminated value: `kind: symbols` with a nonempty `symbols` list of `{path, qualified_symbol, role}`, or `kind: no-reuse` with nonempty `searched_paths` or `searched_terms` and a concrete `reason`. Reject missing or mixed fields before writing any file. The imported `12fe9680b:rust/plangraph-cli/src/spec/start.rs:107–110,167` is the starting producer to extend. Render the selected alternative as the corresponding Markdown rows and ensure the new packet validates during start and again on render.
- The 5/15 from R8 §4 counted a path or identifier, not resolved Reuse. First score the 15 tracked Markdown specs selected by byte-sorting paths at the R8 snapshot, then resolve their references using each spec's recorded commit, or the sample snapshot when absent, recording the fallback. Record separate counts for resolved, justified no-reuse, unresolved and unverifiable base. Freeze the sample commit from R8 plus the item and base IDs in the bundle manifest. Confirm the rule on `skills/plangraph-planning/references/task-contract.md` and the existing renderer's digest and tree checks in the off-main commit. Review r1's 90 percent suggestion is an experiment threshold only.
- Experiment: use four prospective weeks and the preceding four weeks, matched by risk tier, touched capability, effort band and comparable scope. Enroll eligible rendered items before results, count each keeper item once, and use at least 40 matched items in each window. The coordinator exports masked, independently reviewed committed diffs for both windows and uses the shared v1 adjudication format below. Compute confirmed duplicate introductions per 100 delivered items. The renderer supplies Reuse outcomes for in-scope items. Keeper revision exports and validated findings supply spec-driven correction rounds per 100 eligible items. Adopt the 90 percent target only if at least 90 percent of predeclared reuse-applicable items resolve, confirmed duplicates decline by at least 1 per 100, spec-driven correction rounds rise by at most 0 per 100, and no new accepted false symbol resolutions appear. Report justified no-reuse as its own share of all eligible items. Drop on harm or on a complete comparison missing benefit. Missing evidence, sparse pairs, unresolvable baseline, or an initial duplicate rate below the absolute benefit margin is inconclusive and cannot ratchet the target.

## State and ownership

The immutable plan export and Git base, committed spec/card/tree, and the launcher-supplied run values own their respective identities. Each render reads one set, validates both SHA-256 digests, and emits all three bodies only on success. Use existing commit-keyed index cache ownership in `rust/pg-ctx/src/nav/mod.rs::build` and `navigate`. A stale cache retries with the intended base or returns an explicit unresolved/tool error. Preview and refusal leave keeper and brief state intact.

The experiment coordinator exports manifest v1 and versioned JSONL for both windows. The manifest binds UTC bounds, eligibility roster, source pins and relative file paths/digests. Each adjudication row binds cohort, masked item/task and arm or window, matched-pair ID, exact base, result tree, canonical diff digest, blinded adjudicator IDs and deduplicated confirmed introduced capability identities with qualified owner and changed definition. Include explicit assessed-zero, assessed-positive, disagreement and missing-data outcomes. Adjudicate from committed diffs and findings, resolve disagreements independently of assignment, and report optional S1 diagnostics as auxiliary evidence with matching revision and artifact digest. S3 and S4 reuse the same row validator and adjudication rules in `rust/plangraph-cli/src/evidence/duplicate_adjudication.rs` with independent cohort keys and denominators. No row or a disputed row is missing evidence. The coordinator owns enrollment and raw evidence in the bundle directory. A crash leaves no partial role packet or decision.

## Call paths

- E01. `plangraph spec start` validates the versioned plan row and emits the same three-file contract as the spec skill. `plangraph spec render` validates once for writer, review and fix-round output. In real batch `design_ref` dispatch, `rust/plangraph-cli/src/batch_size.rs::read_design` and `batch_spec_facts.rs::render` recognize `spec_format: reuse-v1` before the existing prose-only return (`batch_spec_facts.rs:10–13`). An opted-in packet uses the shared validator even without the old typed-facts marker. Invalid migrated input refuses before rendering or launching. Keep the existing typed-facts branch and legacy archival passthrough with their original marker and digest rules. Retry a fix round against the carried base and actual artifact digests.
- E02. `plangraph spec reuse-trial --bundle DIR` replays the frozen baseline plus matched exports without changing gate admission. Return named adopt, drop or inconclusive with denominators and missing-data reasons. The operator/coordinator decides deployment.

## Reuse

Reuse `12fe9680b:rust/plangraph-cli/src/spec/render.rs::render`, `validate_scope`, `rows.rs::validate` and the earlier start command. Use the existing base `rust/plangraph-cli/src/batch_spec_facts.rs::render` and `rust/pg-ctx/src/nav/mod.rs::navigate` with `Pin` supplied from `build`. Use the card form validated by `src/plangraph/planner/card.py::load_cards_yaml` and retain the existing Rust structured parsing path from the renderer. Avoid a working-tree text search as a substitute for source resolution.

## Tests

- X01. E01, changed. cargo target spec_tools::reuse_resolves_only_unique_symbol_at_the_pinned_base. Asserts B01's true older-base owner with dirty tree and moved, renamed, missing or ambiguous controls.
- X02. E01, changed. cargo target spec_tools::justified_no_reuse_is_distinct_in_the_three_briefs. Asserts B01's distinct typed result and failure for empty, mixed or stale input.
- X03. E01, changed. cargo target spec_tools::start_and_render_validate_both_tree_formats. Generate a colon-header reuse-v1 packet with E01/B01/X01 and drive it through standalone render and the real batch `design_ref` path. Cover both tree headers, wrong hashes, write-set mismatch, dangling IDs and mixed grammar. Verify one identical validated item packet in all three role bodies and an unmodified legacy control.
- X04. E02, changed. cargo target spec_tools::reuse_trial_rescores_sample_and_rejects_rework_regression. Assert 15 distinct baseline rows, no inherited 5/15 numerator, head/diff-bound adjudication in both windows, correct denominators and adopt/drop/inconclusive results with optional S1 evidence omitted.
- X05. E01, new. cargo target spec_tools::start_exports_and_validates_reuse_alternatives. Exercise plan export to start to render with missing, mixed, valid symbol and valid no-reuse inputs. Failed start creates no partial files.
- X06. E01, new. cargo lib test batch_size::tests::design_ref_refuses_stale_migrated_reuse_and_preserves_archived_packet. Invoke `batch_size::brief` with a migrated design_ref that previously passed on prose, move the referenced owner in its pinned tree, and assert refusal. Exercise a successful current packet, unchanged archived prose and legacy typed-facts controls.

## Non-goals

Do not change review votes or seat launch. Do not make 90 percent a gate, blanket-migrate old specs, or infer reusability from name resemblance.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | Typed Reuse resolves at base or records a justified alternative in the three validated briefs and real batch route. | X01 X02 X03 X05 X06 |
| B02 | E02 | Baseline and matched data replay to the declared decision rule and never count unavailable evidence as success. | X04 |

Run the card command and demonstrate the new assertions fail on the base. Maintain mapped docs and existing batch-facts expectations in the same change.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test spec_tools && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib batch_
```

Ship with: EXPERIMENT-INDEXED-REVIEW-NAVIGATION
