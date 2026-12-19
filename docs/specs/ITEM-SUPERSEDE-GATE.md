# ITEM-SUPERSEDE-GATE

- plan_source. Keeper item `plangraph:ITEM-SUPERSEDE-GATE`; operator instructions in the brief and experiment rule 3.76 at `plangraph-data:router/DECISIONS.md:140` (D-6747).
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 3b96f06536e075e54464996b9d099b10b37cef679ebaf0b4da4b4cb8bde7fb77
- tree SHA-256. b275fad972711e41e27b49b406ad19f5e88fe5b9caf644b93ecbe06b044d3e28
- evidence_after_deploy. Seven UTC days of deduplicated candidate pairs, dispositions and independently found misses. Re-query the historical cohort of 16 ready items and record each current disposition.

## Objective

Reject a superseded item at every dispatch door and require a disposition for each similar active definition before insertion or similarity-affecting edit.

## Decision sources

- The operator brief makes `supersedes` an editable directed item link and exposes its inverse as `superseded_by`. Read the current committed definition, canonical item keys and state. An exact key collision remains the existing validation at `src/plangraph/keeper/store_create.py::_create`. `corrects` is a separate existing relationship; do not repurpose its stored rows.
- D-7289 uses the optional card `write_set` as the authoritative file input. Validate repository-relative paths, normalize and deduplicate them, and record the source used. Use title and description when the list is absent. `rust/plangraph-cli/src/keeper_define.rs` sends create fields and the store normalizes incoming definitions at `store_create.py::_normalise_create`.
- D-7289 runs the one-half overlap threshold and durable reconfirmation together as a rule 3.76 experiment. Use Jaccard overlap on lowercase title and description word tokens and whole normalized path tokens from the optional list. Show all qualifying active items in descending score and then key order. Explicit supersession requires an authorized owner's audited reconfirmation edit before another claim. Preserve the existing premise checks in `store_context.py::_claim_premise_facts` and `feeder/selection.rs::reconcile`.
- Measure seven UTC days of candidate pairs, deduplicated by both keys and definition revisions. Count shown pairs by input source, supersedes and other dispositions, and independently found missed pairs. Count claims refused for explicit supersession, audited reconfirmations, and later claim outcomes. Re-query the historical cohort of 16 ready items and record each current disposition. Report the measurements for the operator's keep-or-embeddings decision.

## State and ownership

Keeper owns the forward edge and durable dispositions, scoped to both keys and their definition revisions. Derive the inverse from current edges. `distinct` acknowledges only that pair and revision, `depends_on` records the canonical dependency, and `supersedes` records the canonical edge. Recheck under the store write boundary so a competing definition cannot make a decision stale. Dry-run returns matches and writes nothing. Failure leaves definitions, events and leases unchanged. Refuse self-edges, cross-project edges, cycles and stale acknowledgments. Cancellation and reconfirmation remain audited state transitions.

## Call paths

- Place one Rust policy behind every server mutation boundary, including `store_create.py::create_items`, `::import_items`, `::_create`, `::edit_definition`, `::_edit` and `api_routes.py::_apply_ops`. Trace direct define/edit, apply_batch, md-sync and plan import to the shared mutation before sizing. Under D-7207 port the affected mutation bodies to Rust and delete replaced Python after switching callers. The frozen Python client is not an authoritative validation point.
- Recheck explicit incoming edges where `store_verbs.py::_prepare_claim`, `::_commit_claim` and `::_claim_batch` trust eligibility at the lease fence. Project `superseded_by` into the ready response used by `feeder/selection.rs::eligible`. Keep existing premise checks and add proof they reach every production claim and pick.

## Reuse

Reuse canonical Keeper key/definition normalization, the claim staleness facts, and the existing feeder eligibility predicate. Match once per definition mutation rather than running similarity in the feeder.

## Tests

- `keeper_supersession_blocks_claim_and_feeder` creates a successor through define, asserts both legacy premise refusal and explicit link refusal at claim and native pick, then exercises audited reconfirmation and cancellation. The explicit link assertion fails on the base; use existing premise protection as a positive control.
- `keeper_similarity_requires_bound_dispositions_on_all_writes` drives define/edit, batch preview/apply, md-sync and plan import against an active near copy. Assert failure includes the canonical match, no partial change, successful retry with exhaustive dispositions, and a new refusal after concurrent revision change. The base has no cross-item match decision.

## Non-goals

Embedding implementation, fuzzy feeder dispatch decisions, changing the `corrects` relationship and rewriting completed history are outside this item.

## Acceptance

Run both production-path tests before starting the experiment. The Rust port must cover the shared Keeper mutation and claim boundaries, including any intervening batch port, in the same transaction as the existing definition writes and lease fences. Close that file and caller inventory before implementing the gate.
