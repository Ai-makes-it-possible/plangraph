# REVIEW-EVALSET

- plan_source. Operator item Reviewer eval set: recall, precision, false positives and approve-all rate per seat leg, rescored on prompt, REVIEW.md, model or seat-order change SHA-256 823d186780cc108690ce4050f794dad9adb98ceecc51592203e4f64b60e2fec3
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 07164b4e0b619b45e660d2e9f8554f5017caec464acfcf97a49da807259026b5
- tree SHA-256. 909686e0a16ccf18e7c041f343a502d3ce362ef6014255c2ed9636e6f86b15f2
- evidence_after_deploy. Run the production-format scorer on the authorized corpus using two non-Claude review seats. Store verified Keeper measurements tied to the exact evaluation identity. The operator should confirm the missing clause after '2 non-Claude' before live closure.

## Objective

Measure each review leg against a versioned corpus and require fresh qualifying metrics when the review inputs change.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Reviewer eval set: recall, precision, false positives and approve-all rate per seat leg, rescored on prompt, REVIEW.md, model or seat-order change”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Use the operator-answered plan-v2 excerpt in the brief. The cited throughput investigation is unavailable in main, so link confirmed findings and revert commits by reference after the historical source is available. Preserve at least five seeded defects including two cross-file cases, at least five clean diffs, and at least 20 seeded-defect cases per measured leg as the visible Done clause requests. Corpus rows carry immutable inputs, expected class/location/trigger, evidence source and matching rule.
- Score recall, precision, false-positive rate, repeated findings, cross-file catches, approve-all rate, accepts with zero evidenced findings, false passes linked to miss ledger, useful and acted-on findings, role adherence, grounding, uncertainty, contract adherence, latency and tokens. Report numerators and denominators alongside rates. Count acted-on findings only when linked to a change in the fix delta. Unchecked claims are UNVERIFIED.
- Measure approve-all as the fraction of completed, predeclared mixed case groups for which every case receives a canonical ACCEPT. Each group contains at least one defective and one clean case. Require the predeclared minimum complete-group count before qualification, and report incomplete groups separately. Compute recall over expected defect findings and false positives over clean cases. These metrics have separate denominators.
- Exclude a leg from counting when recall is below 0.6, false-positive rate exceeds 10%, or approve-all exceeds 20%. Boundary equality passes that particular check. Missing denominators or insufficient coverage leave the record unqualified.
- For HIGH reviews compare the same cases, exact served model and prompt except for a deterministic changed-symbol caller list. Adopt only with higher cross-file recall and no precision loss.

## State and ownership

- A completed eval publishes one bounded `review-evalset-v1` reference on an operator-designated, claimed measurement item. The reference holds the Keeper measurement item key, claim epoch, project, repository, profile identity, exact leg and model version, corpus revision, metric counts, case-artifact digest and completion and expiry times. Keep case artifacts separately. Use `add_evidence` with kind `local`, the configured item key and claim epoch, and the existing `/v1/write_receipt` outbox. Key retries by the canonical reference digest and reuse the same queued receipt on an uncertain reply. Extend the Rust `local-check` verifier to recognize this typed reference only for designated measurement items under the project-qualified REVIEW-EVAL prefix. Match the item key against the verifier request, verify required fields, bounds and arithmetic, and retain those fields in the returned `ref`. Keeper's existing `LocalVerifier` delegates to that Rust entry. The trusted claimant owns scoring. A successful write alone does not establish verification.
- `plangraph review evalset sync --item KEY --state DIR --keeper-profile NAME` reads `GET /v1/show?fmt=json&key=KEY` with the named profile in `rust/plangraph-cli/src/site/config.rs::SiteConfig`. Resolve the profile URL, with the Keeper URL as fallback, and use the profile's configured file for request authorization. Publishing requires an explicitly selected write profile and the measurement claim's item key and epoch. A run without publication options produces local scoring only.
- Read the exact item's `evidence` list, accept only `kind=local`, `verified=true` and the eval reference schema, and retain the latest completion for each project, repository, profile and leg, including failing results. Reject ambiguity, scope mismatches and out-of-range clocks. Write the bounded `review-evalset/receipts.json` snapshot under the selected supervisor state using the private atomic record writer and a per-state lock from `rust/worker-core/src/lockfile.rs::try_lock`. Refresh under that lock and refuse a snapshot if its ownership, privacy, format or size is unexpected. Daemon reads are local and never use a caller-supplied path or receipt. Bind its lifetime to the source read and the receipts' expiry. On endpoint failure leave the prior file intact with its original expiry. Dry runs and interrupted or incomplete evals cannot publish or refresh qualification.
- The scorer and daemon use one canonical fingerprint over qualification inputs. Hash the active review template and output-contract bytes exported by the Rust whole, split and CLI renderers, and the exact installed tail bytes for that renderer. Resolve the repository through the registered review target and read REVIEW.md from the reviewed commit with the resolved review flag and approval. Use a distinguished disabled value while the guide is off. Exclude case-specific diff, head, run and seat bytes from the template hash so evaluation can qualify other diffs under the same policy.
- Resolve tools from the effective native launch tool profile, and seat order from the configured catalog order before quota, health and qualification filtering. Use the exact versioned served-model ID mapped to the routed leg in the catalog and require the serving witness to match it. Read the installed corpus revision and immutable version mapping from `policy.review_evalset` in the catalog. Key the mapping by native leg ID and give each entry its provider-qualified immutable model ID and version. Validate that shape in the catalog schema. A mutable alias without a provable resolved version stays unqualified.

## Call paths

- E1. Expose `plangraph review evalset run --leg X` and `sync` through `rust/plangraph-cli/src/review.rs`. Publish and read back through the existing Keeper HTTP contract, then sync on every serving host after scoring and before enabling counted seats. Extend and publicly re-export the bounded read and publish entry points from `rust/plangraph-cli/src/keeper_outbox/mod.rs` so the CLI can call them across the library boundary. Follow `rust/plangraph-cli/src/ci_watch/keeper.rs` for the existing authenticated show request and `src/plangraph/keeper/store_read.py::_show` for the response. The CLI owns Keeper access. The daemon consumes only the local snapshot.
- E2. `rust/pg-spawnd/src/placement.rs::route` resolves the current review inputs, loads the local verified snapshot and passes both to `rust/pg-spawnd/src/review_route.rs::select`. Publish a read-only identity summary in the normal route response so the scorer uses the daemon's actual identity rather than reproducing it. Ordinary, explicit and retry routes check freshness. A missing, stale, malformed or below-threshold receipt cannot count. Preserve the ability to run an explicit advisory eval of an unqualified leg without publishing a counted acceptance. Record the matched receipt and expected model version on qualifying attempts; verify the same identity and actual served version at single, split and deferred counting boundaries. Carry the binding through runs and retry records. Enforce it in the native writer acceptance recorder, the worker-core review join and the CLI seat evaluator shared by foreground and deferred completion. Expiry or a changed identity requires a fresh measurement and sync.
- REVIEW-MD-FINDINGS owns guide opt-in and stable renderer inputs, REVIEW-BLOCK-RULE owns evidence classifications, and REVIEW-ORDER-HYDROGEN-MUSE-SUBQ owns ordered candidates. Require their registered Rust inputs and the native review launch cutover before dispatch. This item adds qualification to those paths and leaves their guide approval, evidence rules and candidate preference intact. Sequence overlapping verdict files with REVIEW-ACCEPT-NEEDS-EXACT-HEAD-CHECK-STAMP.

## Reuse

- Reuse verdict parsing in `rust/worker-core/src/review_split.rs`, the authenticated outbox exported by `rust/plangraph-cli/src/keeper_outbox/mod.rs`, and `rust/worker-core/src/run/record_io.rs::atomic_write_private`. Use the existing Rust dispatch for scorer live seats. Extend `rust/plangraph-cli/src/keeper_policy/local.rs::verify` only for the eval reference schema and preserve the existing local-check verifier for ordinary check receipts.

## Tests

- X1. E1, changed. cargo target review_evalset::evalset_scores_versioned_corpus_and_publishes_keeper_receipt. Asserts B1's at least 20 defect cases plus five clean cases, true and false matches, all metric denominators and typed Keeper read-back. Test file `rust/plangraph-cli/tests/review_evalset.rs` (new).
- X2. E1, changed. cargo target review_evalset::evalset_rejects_stale_or_out_of_threshold_leg. Asserts B2's independent threshold boundaries, exact identity and invalidation on prompt, tail, guide, tools, order or model change. Include equal-recall cases with different all-approve group counts. Test file `rust/plangraph-cli/tests/review_evalset.rs` (new).
- X3. E1, changed. cargo target review_evalset::evalset_caller_list_requires_recall_gain_without_precision_loss. Asserts B3's a paired HIGH fixture accepts a recall increase only when precision is preserved. Test file `rust/plangraph-cli/tests/review_evalset.rs` (new).
- X4. E2, changed. cargo target review_evalset_eligibility::supervisor_uses_fresh_qualifying_leg_receipts. Asserts B4's production sync command reads a fixture Keeper HTTP response and installs the snapshot the actual daemon opens. Through the real route and counting paths, verify matching qualification, individual changes to template, tail, guide, tool profile, order, corpus and model identity, missing or expired snapshots, unverified rows, failed thresholds and served-version mismatch. The fixture may stand in for Keeper HTTP and the reviewer, with no injected daemon receipt reader or pre-seeded passing snapshot. Run the CLI integration target first. X4 resolves the resulting plangraph executable beside its Cargo-supplied daemon executable in the shared target directory and fails if it is absent. Test file `rust/pg-spawnd/tests/review_evalset_eligibility.rs` (new).

## Non-goals

- Keep source and tests in Rust. These fixtures are for correctness review; the eval runner should not require production repositories or network access in its tests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies at least 20 defect cases plus five clean cases, true and false matches, all metric denominators and typed Keeper read-back. | X1 |
| B2 | E1 | The fixture verifies all specified threshold boundaries, exact identity and invalidation on prompt, tail, guide, tools, order or model change. | X2 |
| B3 | E1 | A paired HIGH fixture selects the caller list only for a recall increase with preserved precision. | X3 |
| B4 | E2 | The installed sync and supervisor paths qualify a leg using fresh Keeper read-back and current runtime identity. Missing, stale, mismatched or failing evidence cannot count. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test review_evalset && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_evalset_eligibility`

Update `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md`, `docs/keeper-operations.md`, `docs/routing.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- Confirm the snapshot and receipt maximum ages. Default to one hour since authenticated sync and 24 hours since evaluation completion. A completed rescore and sync are required after an input changes.
- Confirm the predeclared mixed-group count needed for a qualified approve-all rate. Options are one fixed partition of the corpus or repeated complete passes through the same partition. Default to one versioned partition with at least five groups, each mixing clean and defective cases. Confirm the truncated two-non-Claude clause and access to confirmed historical findings.
